//! Shared buffers of 64 KiB (the PC's memory the CPU maps and shaders read
//! and write, as [`Host::shared_buffer`] makes them) placed in heaps made
//! resident once (`MUD_PLACED_SHARED`), not each a committed resource made
//! resident on its own; kept out of `host.rs` for that file's size.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

use super::Host;

/// A piece: one buffer.
pub(crate) const PIECE: u64 = 64 << 10;
/// A heap's bytes: 64 pieces.
const HEAP: u64 = 4 << 20;
/// Pieces in a heap.
const PIECES: u16 = (HEAP / PIECE) as u16;

/// `MUD_PLACED_SHARED` (on by default since 2026-12-11; `0`: off; `MUD_AB` can
/// pick it, for the buffers made from then on): the buffers of 64 KiB the
/// copies of single
/// views' bytes take (`crate::shadow`'s `MUD_EXACT_READY`) are placed in heaps
/// of 4 MiB made resident once, not each a committed resource of its own.
///
/// Why: each committed resource is made resident by itself
/// (`MakeResident`), and the system's work for it holds up other threads: in
/// the user's drive in traffic (play-1797001630) 21,417 calls took 9.3 s, the
/// longest 24 ms, 12,654 of them (2.9 s) for those buffers alone, and in the
/// slowest frames `MakeResident` on threads beside the frame's took 2.9 ms
/// against 0.3. Placed in a heap already resident, a buffer needs none.
///
/// Measured in the walk of 2026-12-11 (release, the user's mode, RT on,
/// `MUD_AB=20,MUD_PLACED_SHARED`, play-1797007200): with it, 0 calls for
/// those buffers against 1,707 (397 ms) in as long without; `MakeResident`
/// on threads beside the frame's 0.028 ms a frame against 0.197; 1,439
/// buffers placed in 5 heaps; the frame's p90 30.7 ms against 32.2, p99
/// 37.8 against 39.9, the mean the same (23.5 against 23.6).
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_PLACED_SHARED") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| on_of(std::env::var("MUD_PLACED_SHARED").ok().as_deref()))
}

/// [`on`] as set: off only for `0`.
fn on_of(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// A heap and its free pieces.
struct Shared {
    heap: ID3D12Heap,
    free: Vec<u16>,
}

struct Heaps(Vec<Shared>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Heaps {}

static HEAPS: Mutex<Heaps> = Mutex::new(Heaps(Vec::new()));

/// Since the start: heaps made, buffers placed, pieces given back.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// For the line of the views' buffers made ahead (`crate::shadow`).
pub(crate) fn line() -> String {
    let c: [u64; 3] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    format!(
        "; placed in heaps made resident once (MUD_PLACED_SHARED {}): {} heaps of 4 MiB, {} buffers placed, {} pieces given back",
        if on() { "on" } else { "off" },
        c[0],
        c[1],
        c[2]
    )
}

impl Host {
    /// A shared buffer of [`PIECE`] bytes placed in a heap made resident
    /// once ([`on`]): mapped, in the common state. `None` if no heap could
    /// be made or the buffer not placed (the caller makes one as before).
    #[track_caller]
    pub(crate) fn placed_shared_buffer(&self) -> Option<(ID3D12Resource, *mut u8)> {
        let caller = std::panic::Location::caller();
        let (heap, at, piece) = {
            let mut heaps = HEAPS.lock().unwrap_or_else(|e| e.into_inner());
            let at = match heaps.0.iter().position(|h| !h.free.is_empty()) {
                Some(at) => at,
                None => {
                    let heap = self.resident_shared_heap(caller)?;
                    heaps.0.push(Shared { heap, free: (0..PIECES).rev().collect() });
                    COUNTS[0].fetch_add(1, Relaxed);
                    heaps.0.len() - 1
                }
            };
            let shared = &mut heaps.0[at];
            let piece = shared.free.pop()?;
            (shared.heap.clone(), at, piece)
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: PIECE,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        // SAFETY: a buffer placed in a live heap of ours at a free piece of
        // it, then mapped.
        let made = unsafe {
            self.device
                .CreatePlacedResource(&heap, u64::from(piece) * PIECE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)
                .and_then(|()| buffer.as_ref().ok_or_else(windows::core::Error::empty)?.Map(0, None, Some(&mut data)))
        };
        let Some(buffer) = buffer.filter(|_| made.is_ok() && !data.is_null()) else {
            give_back(at, piece);
            return None;
        };
        // The piece goes back once the buffer goes and what ran then has run.
        let object = Box::into_raw(Box::new(Gone { methods: &GONE.0, references: AtomicU32::new(1), heap: at, piece }));
        // SAFETY: a COM object of ours (query, add, release); the buffer holds
        // a reference until it goes, and ours is let go after.
        let held = unsafe {
            let unknown = IUnknown::from_raw(object.cast());
            buffer.SetPrivateDataInterface(&KEY, &unknown).is_ok()
        };
        if !held {
            // (The piece stays taken: nothing would give it back.)
            tracing::warn!("a placed shared buffer has no notice of its end: its piece stays taken (MUD_PLACED_SHARED)");
        }
        COUNTS[1].fetch_add(1, Relaxed);
        Some((buffer, data.cast()))
    }

    /// A heap of [`HEAP`] bytes of the PC's memory the CPU maps (write-back)
    /// for buffers, made resident and its mapping waited for, as a shared
    /// buffer is ([`Host::shared_buffer`]).
    fn resident_shared_heap(&self, caller: &'static std::panic::Location<'static>) -> Option<ID3D12Heap> {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: HEAP,
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | super::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation; made resident and its mapping waited for
        // before any buffer is placed in it.
        let made = unsafe {
            self.device.CreateHeap(&desc, &mut heap).and_then(|()| {
                let h = heap.as_ref().ok_or_else(windows::core::Error::empty)?;
                super::resident_at(&self.device, h, caller)?;
                super::mapped_at(&self.device, caller)
            })
        };
        match (made, heap) {
            (Ok(()), Some(heap)) => {
                super::name(&heap, || "shared buffers placed together (MUD_PLACED_SHARED)".into());
                crate::ledger::note(&heap, crate::ledger::slot_at("shared buffers, placed together", caller, false), HEAP, || {
                    "a heap of shared buffers of 4 MiB".into()
                });
                // (`MUD_HEAP_PRIORITY`: the PC's memory, low; 2026-12-13.)
                crate::heap_priority::set(&self.device, &heap, crate::heap_priority::Kind::Staging, HEAP);
                Some(heap)
            }
            (Err(e), _) => {
                tracing::warn!(error = %e, "no heap for placed shared buffers (MUD_PLACED_SHARED)");
                None
            }
            (Ok(()), None) => None,
        }
    }
}

/// Piece `piece` of heap `at` free again.
fn give_back(at: usize, piece: u16) {
    let mut heaps = HEAPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(shared) = heaps.0.get_mut(at) {
        shared.free.push(piece);
        COUNTS[2].fetch_add(1, Relaxed);
    }
}

/// A piece on its way back ([`Gone`]'s end): given back when dropped.
struct Back(usize, u16);

impl Drop for Back {
    fn drop(&mut self) {
        give_back(self.0, self.1);
    }
}

/// The private data key of [`Gone`].
const KEY: GUID = GUID::from_u128(0x6f1c_2e8a_93b4_4d07_a5e2_1c9b_7d40_58f3);

/// Held by a placed buffer: its last release gives its piece back, once
/// what runs then has run (`crate::host::retire`).
#[repr(C)]
struct Gone {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    heap: usize,
    piece: u16,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static GONE: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Gone>()).references.fetch_add(1, Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Gone>()).references.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Gone>());
            crate::host::retire(Back(gone.heap, gone.piece));
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_PLACED_SHARED`: on only for `1`.
    #[test]
    fn shared_buffers_are_placed_unless_told_not_to() {
        assert!(on_of(None) && !on_of(Some("0")) && !on_of(Some(" 0 ")) && on_of(Some("1")));
    }
}
