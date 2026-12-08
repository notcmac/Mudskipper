//! The host side of the title's shader-visible heaps (spec:
//! `spec-descriptors.md`, `spec-binding.md` sections 2-4).
//!
//! Translated shaders index the heaps directly at the title's slot numbers
//! (a table's root dword is its byte offset in the title heap, shifted by
//! the stride), so each host heap mirrors its title heap 1:1:
//!
//! ```text
//! [0, count)           title slots, slot i made from what the title wrote at i
//! [count, null]        null descriptors; `null` is the slot every clamped index reads
//! [2^21 + i]           raw twin of slot i (raw views on): a raw view of a buffer
//!                      view's bytes, else a null raw view
//! ```
//!
//! Every slot starts null (a slot never written is undefined). A slot is
//! (re)made from the record's bytes when they differ from what it was made
//! from; device calls mark the slots they write ([`written`]), and a draw
//! mirrors the slots its tables read ([`HostHeap::mirror`]), which finds
//! what the title's own stores wrote. Each descriptor is made in a CPU-only
//! heap of the thread and copied in: made in place, a slot read by the
//! card meanwhile showed a texture of no size (the driver fills a
//! descriptor step by step; RX 7900 XTX, old engine).
//!
//! Each made slot holds what it shows (the host texture or buffer copy), so
//! nothing a slot names is freed while the slot can still be read.

use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use mudskipper_shader::emit::{SLOT_STRIDES_BYTES, SLOT_STRIDES_COUNT, VIEW_ADDRESSES, VIEW_SIZES};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::blocks::{self, Block};
use super::{Heap, Named, Record, SamplerRecord, Shape, View};
use crate::copies::Copy;
use crate::object::This;
use crate::resource::host::HostSide;

/// Host sampler heaps: 2,048 slots, the last a null sampler the
/// translator's `umin(index, 2047)` reads.
const SAMPLER_SLOTS: u32 = 2048;

// ------------------------------------------------------------ marks

/// A heap's slots written since the mirror last looked, one bit each.
struct Marks {
    bits: Vec<AtomicU64>,
    count: u32,
}

impl Marks {
    fn new(count: u32) -> Marks {
        Marks { bits: (0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(), count }
    }

    fn mark(&self, first: u32, count: u32) {
        for i in first..first.saturating_add(count).min(self.count) {
            self.bits[i as usize / 64].fetch_or(1 << (i % 64), Relaxed);
        }
    }

    /// Every marked slot, the marks cleared.
    fn take(&self) -> Vec<u32> {
        let mut out = Vec::new();
        for (w, word) in self.bits.iter().enumerate() {
            let mut bits = word.swap(0, Relaxed);
            while bits != 0 {
                out.push(w as u32 * 64 + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
        out
    }
}

/// What the engine keeps per shader-visible title heap: its marks, and its
/// host heap once made.
struct Side {
    marks: Marks,
    host: OnceLock<Option<Arc<HostHeap>>>,
}

static SIDES: Mutex<Option<HashMap<usize, Arc<Side>>>> = Mutex::new(None);

fn side_of(heap: This) -> Arc<Side> {
    let mut guard = SIDES.lock().unwrap_or_else(PoisonError::into_inner);
    guard
        .get_or_insert_with(HashMap::new)
        .entry(heap as usize)
        .or_insert_with(|| Arc::new(Side { marks: Marks::new(Heap::of(heap).desc.count), host: OnceLock::new() }))
        .clone()
}

/// The title's device calls wrote `count` slots from `handle`.
pub(crate) fn written(handle: u64, count: u32) {
    let Some(heap) = super::visible_at(handle) else { return };
    let Some(first) = Heap::of(heap).index(handle) else { return };
    side_of(heap).marks.mark(first, count);
}

/// Slots that show a placed texture the title's memory no longer holds
/// (another texture was made over it, or it was freed) get a null view of
/// their kind, and what they held goes once the card ran the work queued
/// (`MUD_SLOT_RELEASE`, on; `=0` off). On the console a stale slot is only
/// a pointer; here it held a card texture for as long as nothing read the
/// slot again: 29,000 such textures filled the card in a loading screen
/// (2026-12-08). A slot read again is made anew from its record.
pub(crate) fn release_retired() -> u64 {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("MUD_SLOT_RELEASE").is_none_or(|v| v != "0")) {
        return 0;
    }
    let heaps: Vec<Arc<HostHeap>> = SIDES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|m| m.values().filter_map(|s| s.host.get().cloned().flatten()).collect())
        .unwrap_or_default();
    let released: u64 = heaps.iter().map(|h| h.release_retired()).sum();
    RELEASED.fetch_add(released, Relaxed);
    released
}

static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Slots let go of a texture the title's memory no longer holds, for the log.
pub(crate) fn released_slots() -> u64 {
    RELEASED.load(Relaxed)
}

/// The host heaps made last (views, samplers): bound for work whose list set
/// no heap of that kind (directly indexed root signatures need both).
static LAST: Mutex<[Option<Arc<HostHeap>>; 2]> = Mutex::new([None, None]);

pub(crate) fn last_heap(sampler: bool) -> Option<Arc<HostHeap>> {
    LAST.lock().unwrap_or_else(PoisonError::into_inner)[usize::from(sampler)].clone()
}

/// The title released `heap`.
pub(crate) fn heap_gone(heap: This) {
    let mut guard = SIDES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(map) = guard.as_mut()
        && let Some(side) = map.remove(&(heap as usize))
        && let Some(Some(host)) = side.host.get()
    {
        // Lists sent before may still read it.
        crate::resource::host::linger_any(Box::new(host.clone()));
    }
}

/// The host heap of shader-visible title heap `heap`, made at first use;
/// slots the title wrote before are made now.
pub(crate) fn host_heap(heap: This) -> Option<Arc<HostHeap>> {
    let side = side_of(heap);
    let host = side
        .host
        .get_or_init(|| match HostHeap::new(Heap::of(heap)) {
            Ok(h) => {
                let h = Arc::new(h);
                LAST.lock().unwrap_or_else(PoisonError::into_inner)[usize::from(h.sampler)] = Some(h.clone());
                Some(h)
            }
            Err(why) => {
                tracing::error!(%why, "a descriptor heap has no host heap");
                crate::watch::faults::note(crate::watch::faults::Fault::DeviceError);
                None
            }
        })
        .clone()?;
    // Slots device calls wrote since: made now, before the draws that read
    // them are recorded.
    let mut needs = Needs::default();
    for i in side.marks.take() {
        host.mirror(i, &mut needs);
    }
    host.held_marks(needs);
    Some(host)
}

// ------------------------------------------------------------ needs

/// What the card needs before a list that reads mirrored slots runs: buffer
/// ranges brought up to date, textures uploaded, and what the list holds.
#[derive(Default)]
pub(crate) struct Needs {
    pub(crate) refresh: Vec<(Arc<Copy>, u64, u64)>,
    /// Ranges shaders may write: snapshot before, back to title memory after.
    pub(crate) writes: Vec<(Arc<Copy>, u64, u64)>,
    pub(crate) uploads: Vec<(u64, crate::resource::ResourceDesc, Arc<HostSide>, u32)>,
    /// Textures read (false) or written through unordered views (true).
    pub(crate) textures: Vec<(Arc<HostSide>, bool)>,
    /// Constants copied into a slot's aligned block at submission: copy,
    /// title address, bytes, block.
    pub(crate) fills: Vec<(Arc<Copy>, u64, u64, Arc<Block>)>,
    /// Targets whose texels a view texture of another format takes before
    /// the list's work: target, view texture.
    pub(crate) aliases: Vec<(Arc<HostSide>, Arc<HostSide>)>,
}

// ------------------------------------------------------------ switches

/// Slots are checked again when memory or resources change
/// (`MUD_SLOT_RECHECK`, on; `=0` off): a slot made before the buffer or
/// texture it names existed, or naming one since released or moved, is made
/// again from the same record, which the title need not write again.
fn recheck() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SLOT_RECHECK").is_none_or(|v| v != "0"))
}

/// What a slot showed before it was made again is kept until lists sent
/// before have run, and lists hold every texture their slots show
/// (`MUD_SLOT_LINGER`, on; `=0` off): shaders index heaps directly, so a
/// slot's old texture may still be read by work in flight, and a freed one
/// read there is a page fault.
pub(crate) fn linger() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SLOT_LINGER").is_none_or(|v| v != "0"))
}

/// Moved on at a present when what a record can name changed since (a
/// resource made or released, memory freed, a copy let go): each slot is
/// checked at most once a frame, however many resources the title makes.
static EPOCH: AtomicU64 = AtomicU64::new(1);
static CHANGED: AtomicBool = AtomicBool::new(false);

/// What records name may have changed: slots are checked again at their
/// first read after the next present.
pub(crate) fn changed() {
    CHANGED.store(true, Relaxed);
}

/// At each present.
pub(crate) fn presented() {
    if CHANGED.swap(false, Relaxed) {
        EPOCH.fetch_add(1, Relaxed);
    }
}

static REMADE: AtomicU64 = AtomicU64::new(0);

/// Slots made again because what they name changed, for the log.
pub(crate) fn remade() -> u64 {
    REMADE.load(Relaxed)
}

// ------------------------------------------------------------ the heap

/// Per slot: the record it was made from, and what it shows.
#[derive(Default)]
struct Made {
    key: [u64; 4],
    held: Option<Arc<dyn Any + Send + Sync>>,
    /// For a buffer view: its range, brought up to date for each list that
    /// reads the slot.
    range: Option<(Arc<Copy>, u64, u64, bool)>,
    upload: Option<(u64, crate::resource::ResourceDesc, Arc<HostSide>, u32)>,
    texture: Option<(Arc<HostSide>, bool)>,
    /// A constant view in an aligned block: copy, title address, bytes.
    block: Option<(Arc<Copy>, u64, u64, Arc<Block>)>,
    /// A view of a target's memory in another format: the target, and the
    /// texture its texels are copied into for each list that reads it.
    alias: Option<(Arc<HostSide>, Arc<HostSide>)>,
    /// Made at all (a record of zeros is a record too).
    done: bool,
    /// The epoch it was last checked at, and what it named then.
    epoch: u64,
    names: usize,
}

const STRIPES: usize = 256;

/// Slots past the title's for views named by address.
const DYNAMIC_SLOTS: u32 = 1 << 18;

/// Presents lists may lag behind the title (the linger time of what they
/// read).
const LAG_PRESENTS: u64 = 3;

pub(crate) struct HostHeap {
    pub(crate) heap: ID3D12DescriptorHeap,
    pub(crate) sampler: bool,
    title_start: u64,
    title_stride: u64,
    title_count: u32,
    /// The null slot clamped indices read (views).
    null: u32,
    dynamic: Mutex<Dynamic>,
    /// Title slots mirrored (the title's count, within the host heap).
    count: u32,
    cpu: usize,
    pub(crate) gpu: u64,
    step: u32,
    twins: bool,
    made: Vec<Mutex<HashMap<u32, Made>>>,
    /// The strides, addresses and sizes table shaders read at `t255,
    /// space1` (views only).
    pub(crate) strides: Option<Strides>,
    /// Marks of slots that were made before a list asked (taken by the next
    /// list's needs).
    pending: Mutex<Needs>,
}

// SAFETY: D3D12 heaps are free-threaded; the rest is locked.
unsafe impl Send for HostHeap {}
// SAFETY: as above.
unsafe impl Sync for HostHeap {}

/// Slots past the title's, for views the title names by address (root
/// views): made once per view, round and round.
#[derive(Default)]
struct Dynamic {
    slots: HashMap<(usize, u64, u64, bool), u32>,
    held: HashMap<u32, Arc<Copy>>,
    next: u32,
    /// The present count at the last time round.
    wrapped: Option<u64>,
}

/// The strides table of a view heap.
pub(crate) struct Strides {
    pub(crate) resource: ID3D12Resource,
    mapped: *mut u8,
}

impl HostHeap {
    fn new(title: &Heap) -> Result<HostHeap, String> {
        let host = crate::host::host().ok_or("no host device")?;
        let device = &host.device;
        let sampler = title.desc.kind == super::SAMPLERS;
        let null = if sampler { SAMPLER_SLOTS - 1 } else { crate::pipeline::shaders::null_slot() };
        let (slots, count, twins) = if sampler {
            (SAMPLER_SLOTS, title.desc.count.min(SAMPLER_SLOTS - 1), false)
        } else {
            let null = crate::pipeline::shaders::null_slot();
            let twins = crate::pipeline::shaders::twins();
            let slots = if twins { 2 * crate::pipeline::shaders::RAW_TWINS } else { null + 1 };
            if title.desc.count > null {
                tracing::warn!(title = title.desc.count, host = null, "a title view heap is bigger than the host's: slots past it read the null slot");
            }
            (slots, title.desc.count.min(null), twins)
        };
        let kind = if sampler { D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER } else { D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV };
        // SAFETY: plain creation on a live device.
        let heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: slots, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, NodeMask: 0 })
        }
        .map_err(|e| format!("no host heap of {slots}: {e}"))?;
        // SAFETY: plain queries.
        let (cpu, gpu, step) = unsafe { (heap.GetCPUDescriptorHandleForHeapStart().ptr, heap.GetGPUDescriptorHandleForHeapStart().ptr, device.GetDescriptorHandleIncrementSize(kind)) };
        let strides = (!sampler).then(|| Strides::new(device)).transpose()?;
        let made = HostHeap {
            heap,
            sampler,
            title_start: title.start,
            title_stride: title.stride(),
            title_count: title.desc.count,
            null,
            dynamic: Mutex::new(Dynamic::default()),
            count,
            cpu,
            gpu,
            step,
            twins,
            made: (0..STRIPES).map(|_| Mutex::new(HashMap::new())).collect(),
            strides,
            pending: Mutex::new(Needs::default()),
        };
        made.fill_null(device, slots)?;
        tracing::info!(sampler, slots, title_slots = title.desc.count, "host descriptor heap made");
        Ok(made)
    }

    /// Every slot null, made once in a CPU-only block and doubled by copies.
    fn fill_null(&self, device: &ID3D12Device, slots: u32) -> Result<(), String> {
        let kind = if self.sampler { D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER } else { D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV };
        let block = 65536.min(slots);
        // SAFETY: plain creation; the block is a CPU-only heap of ours.
        let cpu: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: block, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE, NodeMask: 0 }) }
            .map_err(|e| e.to_string())?;
        // SAFETY: as above.
        let base = unsafe { cpu.GetCPUDescriptorHandleForHeapStart() };
        let at = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base.ptr + (i * self.step) as usize };
        let fill_block = |make: &dyn Fn(D3D12_CPU_DESCRIPTOR_HANDLE)| {
            make(at(0));
            let mut n = 1;
            while n < block {
                let k = n.min(block - n);
                // SAFETY: both ranges inside our CPU heap.
                unsafe { device.CopyDescriptorsSimple(k, at(n), at(0), kind) };
                n += k;
            }
        };
        let copy_over = |from: u32, to: u32| {
            let mut i = from;
            while i < to {
                let k = block.min(to - i);
                // SAFETY: inside the visible heap and the block.
                unsafe { device.CopyDescriptorsSimple(k, self.cpu_at(i), at(0), kind) };
                i += k;
            }
        };
        if self.sampler {
            fill_block(&|h| null_sampler(device, h));
            copy_over(0, slots);
        } else {
            fill_block(&|h| null_view(device, h));
            let first_twin = if self.twins { crate::pipeline::shaders::RAW_TWINS } else { slots };
            copy_over(0, first_twin);
            if self.twins {
                fill_block(&|h| null_raw(device, h));
                copy_over(first_twin, slots);
            }
        }
        Ok(())
    }

    /// [`release_retired`] for this heap.
    fn release_retired(&self) -> u64 {
        if self.sampler {
            return 0;
        }
        let Some(host) = crate::host::host() else { return 0 };
        let mut released = 0;
        for stripe in &self.made {
            let mut stripe = stripe.lock().unwrap_or_else(PoisonError::into_inner);
            let gone: Vec<u32> = stripe.iter().filter(|(_, m)| m.texture.as_ref().is_some_and(|(s, _)| s.retired.load(Relaxed))).map(|(&i, _)| i).collect();
            for i in gone {
                // A null view of the kind the record describes; a record
                // the title wrote since is made at its next read.
                let at = self.title_start + u64::from(i) * self.title_stride;
                if let Some(Named::Placed { unordered, shape, .. }) = Record::read(at).named() {
                    null_like(&host.device, unordered, &shape.view, self.cpu_at(i));
                } else {
                    continue;
                }
                if let Some(old) = stripe.remove(&i) {
                    crate::resource::host::linger_any(Box::new(old));
                    released += 1;
                }
            }
        }
        released
    }

    fn cpu_at(&self, i: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.cpu + i as usize * self.step as usize }
    }

    /// The title slot of handle `handle`, if it is one this heap mirrors.
    pub(crate) fn slot_of(&self, handle: u64) -> Option<u32> {
        let off = handle.checked_sub(self.title_start)?;
        let i = off / self.title_stride;
        (off % self.title_stride == 0 && i < u64::from(self.count)).then_some(i as u32)
    }

    /// Slots made before any list asked (device calls): their needs go to
    /// the next list that reads this heap.
    fn held_marks(&self, needs: Needs) {
        let mut p = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        p.refresh.extend(needs.refresh);
        p.writes.extend(needs.writes);
        p.uploads.extend(needs.uploads);
        p.textures.extend(needs.textures);
        p.fills.extend(needs.fills);
        p.aliases.extend(needs.aliases);
    }

    /// Takes the needs of slots made outside a list.
    pub(crate) fn take_pending(&self, into: &mut Needs) {
        let mut p = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        into.refresh.append(&mut p.refresh);
        into.writes.append(&mut p.writes);
        into.uploads.append(&mut p.uploads);
        into.textures.append(&mut p.textures);
        into.fills.append(&mut p.fills);
        into.aliases.append(&mut p.aliases);
    }

    /// Makes slot `i` from what the title wrote there, if that changed, and
    /// adds what a list reading it needs.
    pub(crate) fn mirror(&self, i: u32, needs: &mut Needs) {
        if i >= self.count {
            return;
        }
        let at = self.title_start + u64::from(i) * self.title_stride;
        let key = if self.sampler {
            let r = SamplerRecord::read(at);
            [u64::from(r.tag) | u64::from(r.id) << 32, r.check, 0, 0]
        } else {
            let r = Record::read(at);
            [u64::from(r.tag) | u64::from(r.kind) << 32, r.a, r.b, r.c]
        };
        let mut stripe = self.made[i as usize % STRIPES].lock().unwrap_or_else(PoisonError::into_inner);
        let made = stripe.entry(i).or_default();
        let check = !self.sampler && recheck();
        let epoch = EPOCH.load(Relaxed);
        let mut again = !made.done || made.key != key;
        if !again && check && made.epoch != epoch {
            made.epoch = epoch;
            if self.names(at) != made.names {
                again = true;
                REMADE.fetch_add(1, Relaxed);
            }
        }
        if again {
            let mut fresh = self.make(i, at, key);
            if check {
                fresh.epoch = epoch;
                fresh.names = self.names(at);
            }
            let old = std::mem::replace(made, fresh);
            if linger() && (old.held.is_some() || old.block.is_some()) {
                crate::resource::host::linger_any(Box::new(old));
            }
        }
        if let Some((copy, a, len, block)) = &made.block {
            needs.fills.push((copy.clone(), *a, *len, block.clone()));
        }
        if let Some((target, view)) = &made.alias {
            needs.aliases.push((target.clone(), view.clone()));
        }
        if let Some((copy, a, len, writes)) = &made.range {
            needs.refresh.push((copy.clone(), *a, *len));
            if *writes {
                needs.writes.push((copy.clone(), *a, *len));
            }
        }
        if let Some(u) = &made.upload {
            needs.uploads.push(u.clone());
        }
        if let Some(t) = &made.texture {
            needs.textures.push(t.clone());
        }
    }

    /// The title address and bytes of the buffer view slot `i` was made
    /// from (none for other views).
    pub(crate) fn range_of(&self, i: u32) -> Option<(u64, u64)> {
        let stripe = self.made[i as usize % STRIPES].lock().unwrap_or_else(PoisonError::into_inner);
        stripe.get(&i)?.range.as_ref().map(|(_, a, len, _)| (*a, *len))
    }

    /// Every buffer view this heap holds, for programs that pick slots by
    /// a computed index (nothing tells which they read).
    pub(crate) fn all_buffers(&self, needs: &mut Needs) {
        for stripe in &self.made {
            let stripe = stripe.lock().unwrap_or_else(PoisonError::into_inner);
            for made in stripe.values() {
                if let Some((copy, a, len, block)) = &made.block {
                    needs.fills.push((copy.clone(), *a, *len, block.clone()));
                }
                if let Some((copy, a, len, writes)) = &made.range {
                    needs.refresh.push((copy.clone(), *a, *len));
                    if *writes {
                        needs.writes.push((copy.clone(), *a, *len));
                    }
                }
            }
        }
    }

    /// Whether title handle `handle` lies in this heap's title range.
    pub(crate) fn holds(&self, handle: u64) -> bool {
        handle >= self.title_start && handle < self.title_start + u64::from(self.title_count) * self.title_stride
    }

    /// The byte offset of `handle` in the title heap (a table's user data).
    pub(crate) fn offset_of(&self, handle: u64) -> u32 {
        handle.saturating_sub(self.title_start) as u32
    }

    /// The card handle of host slot `i`.
    pub(crate) fn gpu_slot(&self, i: u32) -> u64 {
        self.gpu + u64::from(i) * u64::from(self.step)
    }

    /// A slot past the title's holding a raw view of `copy` from
    /// `first_byte` (16-aligned in the copy) for `bytes`, or a null raw
    /// view (no copy): made once per view and kept while slots last.
    pub(crate) fn dynamic_raw(&self, view: Option<(&Arc<Copy>, u64, u64)>, unordered: bool) -> Option<u32> {
        if self.sampler {
            return None;
        }
        let key = view.map_or((0, 0, 0, unordered), |(c, a, b)| (Arc::as_ptr(c) as usize, a, b, unordered));
        let mut d = self.dynamic.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&slot) = d.slots.get(&key) {
            return Some(slot);
        }
        // 2^18 slots round and round (the old engine's dynamic run: 2^16 ran
        // out in the world). Lists hold the copies they bound, so letting
        // the slots' hold go at each round frees copies nothing uses.
        let (first, end) = (self.count, self.null.min(self.count.saturating_add(DYNAMIC_SLOTS)));
        if end.saturating_sub(first) < 64 {
            return None;
        }
        if d.next < first || d.next >= end {
            d.next = first;
            d.slots.clear();
            let held = std::mem::take(&mut d.held);
            let now = crate::watch::frames::presents();
            if linger() {
                crate::resource::host::linger_any(Box::new(held));
            }
            // Round again within the lists' lag: slots lists in flight may
            // still read are made anew.
            if d.wrapped.is_some_and(|w| now < w + LAG_PRESENTS) {
                crate::watch::faults::note(crate::watch::faults::Fault::EmptiedWhileRead);
            }
            d.wrapped = Some(now);
        }
        let slot = d.next;
        d.next += 1;
        let device = &crate::host::host()?.device;
        let staging = staging(false);
        match view {
            Some((copy, a, b)) if inside(copy, a, b.max(4)) => {
                let first_el = (a - copy.start) / 4;
                let n = (b / 4).max(1) as u32;
                // SAFETY: views inside the copy, into our staging slot.
                unsafe {
                    if unordered {
                        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                            Format: DXGI_FORMAT_R32_TYPELESS,
                            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_UAV { FirstElement: first_el, NumElements: n, StructureByteStride: 0, CounterOffsetInBytes: 0, Flags: D3D12_BUFFER_UAV_FLAG_RAW },
                            },
                        };
                        device.CreateUnorderedAccessView(copy.target(), None, Some(&desc), staging);
                    } else {
                        raw_view(device, copy, a, b, staging);
                    }
                }
                if let Some(s) = &self.strides {
                    s.set(slot, Some((a, b)), 4);
                }
                d.held.insert(slot, copy.clone());
            }
            _ => {
                if unordered {
                    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: 1, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() } },
                    };
                    // SAFETY: a null view into our staging slot.
                    unsafe { device.CreateUnorderedAccessView(None, None, Some(&desc), staging) };
                } else {
                    null_raw(device, staging);
                }
                d.held.remove(&slot);
            }
        }
        self.put(device, slot, staging, true);
        d.slots.insert(key, slot);
        Some(slot)
    }

    /// Makes slot `i` (title record at `at`, bytes `key`).
    fn make(&self, i: u32, at: u64, key: [u64; 4]) -> Made {
        let Some(host) = crate::host::host() else { return Made { key, done: true, ..Made::default() } };
        let device = &host.device;
        let staging = staging(self.sampler);
        let mut made = Made { key, done: true, ..Made::default() };
        if self.sampler {
            match SamplerRecord::read(at).named() {
                Some(s) => {
                    let desc = D3D12_SAMPLER_DESC {
                        Filter: D3D12_FILTER(s.filter as i32),
                        AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                        AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                        AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                        MipLODBias: f32::from_bits(s.bias),
                        MaxAnisotropy: s.anisotropy,
                        ComparisonFunc: D3D12_COMPARISON_FUNC(s.compare as i32),
                        BorderColor: s.border.map(f32::from_bits),
                        MinLOD: f32::from_bits(s.min_lod),
                        MaxLOD: f32::from_bits(s.max_lod),
                    };
                    // SAFETY: into our staging slot.
                    unsafe { device.CreateSampler(&desc, staging) };
                }
                None => null_sampler(device, staging),
            }
            self.put(device, i, staging, false);
            return made;
        }
        let view = Record::read(at).named();
        let mut twin = None;
        match view {
            Some(Named::Constant { address, size }) => {
                if let Some(copy) = crate::copies::find(address) {
                    let gpu = copy.gpu_at(address);
                    let len = u64::from(size).clamp(256, 65536).next_multiple_of(256).min(copy.left(address).next_multiple_of(256));
                    if gpu % 256 == 0 && len > 0 {
                        let desc = D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: gpu, SizeInBytes: len as u32 };
                        // SAFETY: into our staging slot.
                        unsafe { device.CreateConstantBufferView(Some(&desc), staging) };
                        twin = Some(TwinOf::Constant(desc));
                        made.range = Some((copy.clone(), address, u64::from(size).min(copy.left(address)), false));
                        made.held = Some(copy);
                    } else if let Some(block) = (blocks::on() && len > 0).then(|| blocks::take(len)).flatten() {
                        // Not on 256 bytes on the host: a block that is,
                        // filled for each list that reads the slot.
                        let desc = D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: block.gpu(), SizeInBytes: len as u32 };
                        // SAFETY: into our staging slot.
                        unsafe { device.CreateConstantBufferView(Some(&desc), staging) };
                        twin = Some(TwinOf::Constant(desc));
                        let bytes = u64::from(size).min(copy.left(address)).min(len);
                        made.range = Some((copy.clone(), address, bytes, false));
                        made.block = Some((copy.clone(), address, bytes, block));
                        made.held = Some(copy);
                    } else {
                        null_cbv(device, staging);
                        not_aligned();
                    }
                } else {
                    null_cbv(device, staging);
                }
            }
            Some(Named::Entry(v)) => {
                twin = self.entry(device, &v, staging, &mut made);
            }
            Some(Named::Placed { unordered, shape, address }) => {
                twin = self.placed(device, unordered, &shape, address, staging, &mut made);
            }
            None => null_view(device, staging),
        }
        self.put(device, i, staging, true);
        if self.twins {
            let twin_staging = staging_twin();
            match twin {
                Some(TwinOf::Raw(copy, first_byte, bytes)) => raw_view(device, &copy, first_byte, bytes, twin_staging),
                Some(TwinOf::Constant(desc)) => {
                    // SAFETY: into our staging slot.
                    unsafe { device.CreateConstantBufferView(Some(&desc), twin_staging) }
                }
                None => null_raw(device, twin_staging),
            }
            // SAFETY: inside the visible heap; from our staging slot.
            unsafe { device.CopyDescriptorsSimple(1, self.cpu_at(crate::pipeline::shaders::RAW_TWINS + i), twin_staging, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
        }
        if let Some(s) = &self.strides {
            s.set(i, made.range.as_ref().map(|(_, a, len, _)| (*a, *len)), stride_of(&view));
        }
        made
    }

    /// What the view record at `at` names now (the copy or host texture it
    /// would show; 0 for none), to tell whether a made slot is still right.
    fn names(&self, at: u64) -> usize {
        let copy = |c: Option<Arc<Copy>>| c.map_or(0, |c| Arc::as_ptr(&c) as usize);
        match Record::read(at).named() {
            Some(Named::Constant { address, .. }) => copy(crate::copies::find(address)),
            Some(Named::Entry(v)) if v.resource != 0 => {
                let r = crate::resource::Resource::of(v.resource as This);
                if r.desc.dimension == crate::resource::BUFFER {
                    copy(crate::copies::find(r.address))
                } else {
                    crate::resource::host::side(v.resource as This).map_or(0, |s| shown(&s))
                }
            }
            Some(Named::Placed { unordered, shape, address }) if address != 0 => {
                if shape.resource[0] == crate::resource::BUFFER {
                    let width = u64::from(shape.resource[4]) | u64::from(shape.resource[5]) << 32;
                    if width > 0 { copy(crate::copies::find(address)) } else { 0 }
                } else if unordered {
                    0
                } else {
                    crate::resource::host::placed(address, &shape.resource).map_or(0, |(s, _)| shown(&s))
                }
            }
            _ => 0,
        }
    }

    fn put(&self, device: &ID3D12Device, i: u32, from: D3D12_CPU_DESCRIPTOR_HANDLE, views: bool) {
        let kind = if views { D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV } else { D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER };
        // SAFETY: inside the visible heap; from our staging slot.
        unsafe { device.CopyDescriptorsSimple(1, self.cpu_at(i), from, kind) };
    }

    /// A view of a resource object.
    fn entry(&self, device: &ID3D12Device, v: &View, staging: D3D12_CPU_DESCRIPTOR_HANDLE, made: &mut Made) -> Option<TwinOf> {
        if v.resource == 0 {
            null_like(device, v.unordered, &v.desc, staging);
            return None;
        }
        let r = crate::resource::Resource::of(v.resource as This);
        if r.desc.dimension == crate::resource::BUFFER {
            let Some(copy) = crate::copies::find(r.address) else {
                null_like(device, v.unordered, &v.desc, staging);
                return None;
            };
            return buffer_view(device, &copy, r.address, r.desc.width, v.unordered, v.described.then_some(&v.desc), staging, made);
        }
        let Some(side) = crate::resource::host::side(v.resource as This) else {
            null_like(device, v.unordered, &v.desc, staging);
            return None;
        };
        let first = if v.unordered && side.rest.contains(D3D12_RESOURCE_STATE_DEPTH_READ) {
            // Depth written through an unordered view: its colour twin.
            let Some(twin) = side.twin.clone() else {
                null_like(device, true, &v.desc, staging);
                crate::watch::faults::note(crate::watch::faults::Fault::DrawDropped);
                return None;
            };
            texture_view(device, &twin, true, v.described.then_some(&v.desc), staging)
        } else {
            texture_view(device, &side, v.unordered, v.described.then_some(&v.desc), staging)
        };
        made.upload = Some((r.address, r.desc, side.clone(), first));
        made.texture = Some((side.clone(), v.unordered));
        made.held = Some(side);
        None
    }

    /// A view of title-placed memory.
    fn placed(&self, device: &ID3D12Device, unordered: bool, shape: &Shape, address: u64, staging: D3D12_CPU_DESCRIPTOR_HANDLE, made: &mut Made) -> Option<TwinOf> {
        let words = shape.view;
        if address == 0 {
            // A view of a streamed texture made before it has memory: null
            // until the title writes the slot again.
            null_like(device, unordered, &words, staging);
            return None;
        }
        if shape.resource[0] == crate::resource::BUFFER {
            let width = u64::from(shape.resource[4]) | u64::from(shape.resource[5]) << 32;
            let Some(copy) = (width > 0).then(|| crate::copies::find_span(address, width)).flatten() else {
                null_like(device, unordered, &words, staging);
                return None;
            };
            return buffer_view(device, &copy, address, width, unordered, Some(&words), staging, made);
        }
        if crate::resource::host::aliases()
            && let Some(target) = target_at(address, &shape.resource)
        {
            // A view placed in a render target's (or depth or unordered
            // texture's) memory: its picture is the target's, which lives on
            // the card alone.
            let view = crate::resource::pc_format(words[0]);
            let family = crate::resource::family;
            let same = family(view) == family(target.format) || family(crate::resource::target_format(view)) == family(target.format);
            if same {
                let shows = if unordered && target.rest.contains(D3D12_RESOURCE_STATE_DEPTH_READ) { target.twin.clone() } else { Some(target.clone()) };
                if let Some(shows) = shows {
                    texture_view(device, &shows, unordered, Some(&words), staging);
                    made.texture = Some((target.clone(), unordered));
                    made.held = Some(target);
                    ALIASED.fetch_add(1, Relaxed);
                    return None;
                }
            } else if !unordered
                && crate::resource::element(view).is_some()
                && crate::resource::element(view) == crate::resource::element(target_member(target.format))
                && let Some((side, _)) = crate::resource::host::placed(address, &shape.resource)
            {
                // Another format of the same element size (light packed as
                // R9G9B9E5 in R32_UINT targets): a texture of the view's
                // format the target's texels are copied into per list.
                side.card_written.store(true, Relaxed);
                texture_view(device, &side, false, Some(&words), staging);
                made.alias = Some((target, side.clone()));
                made.texture = Some((side.clone(), false));
                made.held = Some(side);
                ALIASED.fetch_add(1, Relaxed);
                return None;
            }
            NOT_ALIASED.fetch_add(1, Relaxed);
        }
        if unordered {
            // A texture written through a placed view of memory no target
            // holds: nothing on the host takes those writes (counted).
            null_like(device, true, &words, staging);
            crate::watch::faults::note(crate::watch::faults::Fault::DrawDropped);
            return None;
        }
        let Some((side, desc)) = crate::resource::host::placed(address, &shape.resource) else {
            null_like(device, false, &words, staging);
            return None;
        };
        let first = texture_view(device, &side, false, Some(&words), staging);
        made.upload = Some((address, desc, side.clone(), first));
        made.texture = Some((side.clone(), false));
        made.held = Some(side);
        None
    }
}

/// What a slot's raw twin is made of.
enum TwinOf {
    /// A raw view of a buffer copy: first byte and bytes.
    Raw(Arc<Copy>, u64, u64),
    Constant(D3D12_CONSTANT_BUFFER_VIEW_DESC),
}

fn not_aligned() {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    if SEEN.fetch_add(1, Relaxed) == 0 {
        tracing::warn!("a constant buffer view not on 256 bytes on the host and no block for it: it reads zeros");
    }
}

/// Whether `format` may describe a raw buffer view: none, or a typeless
/// one (the title writes R32_TYPELESS, the one format D3D12 takes for raw
/// views; until 2026-12-08 only 0 and 1 passed, so every raw view the title
/// made was a null view and full-screen rectangles drew nothing).
fn raw_format_ok(format: u32) -> bool {
    matches!(format, 0 | 1 | 39)
}

/// A buffer view of `copy` for a title buffer at `base` of `width` bytes.
#[allow(clippy::too_many_arguments)]
fn buffer_view(
    device: &ID3D12Device,
    copy: &Arc<Copy>,
    base: u64,
    width: u64,
    unordered: bool,
    words: Option<&[u32; 10]>,
    staging: D3D12_CPU_DESCRIPTOR_HANDLE,
    made: &mut Made,
) -> Option<TwinOf> {
    // The view's elements: from the description (buffer union at word 4
    // for shader views, word 2 for unordered ones), else the whole buffer
    // as raw dwords.
    let (format, first, elements, stride, raw) = match words {
        Some(w) => {
            let u = if unordered { 2 } else { 4 };
            let flags = if unordered { w[8] } else { w[u + 4] };
            (crate::resource::pc_format(w[0]), u64::from(w[u]) | u64::from(w[u + 1]) << 32, u64::from(w[u + 2]), w[u + 3], flags & 1 != 0)
        }
        None => (0, 0, width / 4, 0, true),
    };
    let element = match (raw, stride, format) {
        (true, _, _) => 4,
        (false, s, _) if s > 0 => u64::from(s),
        (false, 0, f) => crate::resource::element(f).map_or(0, |(bytes, _)| bytes),
        _ => 0,
    };
    let start = base + first * element;
    let bytes = elements * element;
    let fits = element > 0
        && bytes > 0
        && start + bytes <= base + width
        && stride <= 2048
        && stride % 4 == 0
        && (!raw || (start - copy.start).is_multiple_of(16))
        && (!raw || raw_format_ok(format))
        && inside(copy, start, bytes);
    if !fits {
        null_like(device, unordered, words.unwrap_or(&[0; 10]), staging);
        return None;
    }
    let first_host = (start - copy.start) / element;
    // SAFETY: into our staging slot; the views lie inside the copy.
    unsafe {
        if unordered {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT(if stride > 0 { 0 } else { format as i32 }) },
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: first_host,
                        NumElements: elements as u32,
                        StructureByteStride: if raw { 0 } else { stride },
                        CounterOffsetInBytes: 0,
                        Flags: if raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAG_NONE },
                    },
                },
            };
            device.CreateUnorderedAccessView(copy.target(), None, Some(&desc), staging);
        } else {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT(if stride > 0 { 0 } else { format as i32 }) },
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                // The console has no component mapping.
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first_host,
                        NumElements: elements as u32,
                        StructureByteStride: if raw { 0 } else { stride },
                        Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
                    },
                },
            };
            device.CreateShaderResourceView(copy.target(), Some(&desc), staging);
        }
    }
    made.range = Some((copy.clone(), start, bytes, unordered));
    made.held = Some(copy.clone());
    let twin_start = start & !15;
    Some(TwinOf::Raw(copy.clone(), twin_start, (start + bytes - twin_start).next_multiple_of(4)))
}

/// The SRV format a view names for a host copy in `copy` format: the
/// view's, where it is of the copy's family; depth views as the colour
/// format that reads them; else the copy's own.
pub(crate) fn srv_format(view: u32, copy: u32, unordered: bool) -> u32 {
    const DEPTH_AS_COLOUR: [(u32, u32); 8] = [(40, 41), (45, 46), (55, 56), (20, 21), (39, 41), (44, 46), (53, 56), (19, 21)];
    let view = crate::resource::pc_format(view);
    let view = DEPTH_AS_COLOUR.iter().find(|(d, _)| *d == view).map_or(view, |&(_, c)| c);
    let copy_typeless = crate::resource::family(copy) == copy;
    let mut f = if view == 0 {
        DEPTH_AS_COLOUR.iter().find(|(d, _)| *d == copy).map_or(copy, |&(_, c)| c)
    } else if crate::resource::family(view) == crate::resource::family(copy) {
        if copy_typeless { view } else { copy }
    } else if copy_typeless {
        DEPTH_AS_COLOUR.iter().find(|(d, _)| *d == copy).map_or(view, |&(_, c)| c)
    } else {
        copy
    };
    if unordered && let Some(&(_, linear)) = crate::resource::SRGB.iter().find(|(s, _)| *s == f) {
        f = linear;
    }
    f
}

/// A view of a host texture.
/// A texture and the first level the card holds its picture from, as one
/// value (pointers stay under 2^48): a slot named by it is made again when
/// larger levels come up.
fn shown(side: &Arc<HostSide>) -> usize {
    Arc::as_ptr(side) as usize ^ ((side.from() as usize & 0xffff) << 48)
}

/// The first level a shader view of `words` shows (texture views: word 4,
/// MostDetailedMip in every dimension that has levels).
fn first_level(words: Option<&[u32; 10]>) -> u32 {
    match words {
        Some(w) if matches!(w[1], 2..=5 | 8..=10) => w[4],
        _ => 0,
    }
}

/// Makes a view of `side`; returns the first level the view asks for (the
/// level uploads start from). A read view of a texture the title fills
/// shows no larger level than the card holds the title's picture of: until
/// those come up it shows the old picture at less detail, never another
/// texture's bytes or nothing.
fn texture_view(device: &ID3D12Device, side: &HostSide, unordered: bool, words: Option<&[u32; 10]>, staging: D3D12_CPU_DESCRIPTOR_HANDLE) -> u32 {
    let asked = if unordered { 0 } else { first_level(words) };
    let held = side.from();
    let show = if !unordered
        && crate::resource::host::levels()
        && side.fills
        && !side.card_written.load(Relaxed)
        && held != crate::resource::host::NONE
        && held > asked
        && held < side.mips
    {
        HELD.fetch_add(1, Relaxed);
        held
    } else {
        asked
    };
    // SAFETY: into our staging slot, of a live texture; the descriptions
    // are PC's layouts, word for word.
    unsafe {
        match (unordered, words) {
            (false, Some(w)) => {
                let mut w = *w;
                if show > asked {
                    w[4] = show;
                    if w[5] != u32::MAX {
                        w[5] = w[5].saturating_sub(show - asked).max(1);
                    }
                }
                let mut desc: D3D12_SHADER_RESOURCE_VIEW_DESC = std::mem::transmute_copy(&w);
                let view = if crate::resource::pc_format(w[0]) == 0 { side.default_view_format() } else { w[0] };
                desc.Format = DXGI_FORMAT(srv_format(view, side.format, false) as i32);
                desc.Shader4ComponentMapping = if w[2] == 0 { D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING } else { w[2] };
                device.CreateShaderResourceView(&side.resource, Some(&desc), staging);
            }
            (true, Some(w)) => {
                let mut desc: D3D12_UNORDERED_ACCESS_VIEW_DESC = std::mem::transmute_copy(w);
                let view = if crate::resource::pc_format(w[0]) == 0 { side.default_view_format() } else { w[0] };
                desc.Format = DXGI_FORMAT(srv_format(view, side.format, true) as i32);
                device.CreateUnorderedAccessView(&side.resource, None, Some(&desc), staging);
            }
            (false, None) => {
                let typed = srv_format(side.default_view_format(), side.format, false);
                if typed == side.format && show == 0 {
                    device.CreateShaderResourceView(&side.resource, None, staging);
                } else {
                    let desc = default_srv(side, typed, show);
                    device.CreateShaderResourceView(&side.resource, Some(&desc), staging);
                }
            }
            (true, None) => device.CreateUnorderedAccessView(&side.resource, None, None, staging),
        }
    }
    asked
}

static HELD: AtomicU64 = AtomicU64::new(0);
static ALIASED: AtomicU64 = AtomicU64::new(0);
static NOT_ALIASED: AtomicU64 = AtomicU64::new(0);

/// Views made over targets' memory, and those whose format could not be
/// matched (they read the title's memory, which the target never reached).
pub(crate) fn alias_counts() -> (u64, u64) {
    (ALIASED.load(Relaxed), NOT_ALIASED.load(Relaxed))
}

/// The host side of a target (render target, depth or unordered texture)
/// that starts at `address` with the same size as resource words `words`.
fn target_at(address: u64, words: &[u32; 14]) -> Option<Arc<HostSide>> {
    let (r, offset) = crate::resource::at(address)?;
    let res = crate::resource::Resource::of(r);
    let d = crate::resource::host::desc_of(words);
    let fits = offset == 0
        && !res.is_buffer()
        && res.desc.flags & 7 != 0
        && res.desc.width == d.width
        && res.desc.height == d.height
        && res.desc.depth_or_array_size == d.depth_or_array_size;
    fits.then(|| crate::resource::host::side(r)).flatten()
}

/// A typed member of a typeless family, for element sizes.
fn target_member(format: u32) -> u32 {
    match format {
        39 => 41,
        53 => 54,
        27 => 28,
        f => f,
    }
}

/// Views made on fewer levels than asked (the larger ones not up yet).
pub(crate) fn held_views() -> u64 {
    HELD.load(Relaxed)
}

fn default_srv(side: &HostSide, format: u32, first: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    // SAFETY: a plain query.
    let d = unsafe { side.resource.GetDesc() };
    let mut desc = D3D12_SHADER_RESOURCE_VIEW_DESC { Format: DXGI_FORMAT(format as i32), Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, ..Default::default() };
    match d.Dimension {
        D3D12_RESOURCE_DIMENSION_TEXTURE3D => {
            desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE3D;
            desc.Anonymous.Texture3D = D3D12_TEX3D_SRV { MostDetailedMip: first, MipLevels: u32::MAX, ..Default::default() };
        }
        _ if d.DepthOrArraySize > 1 => {
            desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
            desc.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MostDetailedMip: first, MipLevels: u32::MAX, ArraySize: u32::from(d.DepthOrArraySize), ..Default::default() };
        }
        _ => {
            desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
            desc.Anonymous.Texture2D = D3D12_TEX2D_SRV { MostDetailedMip: first, MipLevels: u32::MAX, ..Default::default() };
        }
    }
    desc
}

/// The element stride a slot's buffer view has, for the strides table.
fn stride_of(view: &Option<Named>) -> u32 {
    match view {
        Some(Named::Entry(v)) if v.described => {
            let u = if v.unordered { 2 } else { 4 };
            if v.desc[u + 3] > 0 { v.desc[u + 3] } else { crate::resource::element(v.desc[0]).map_or(4, |(b, _)| b as u32) }
        }
        Some(Named::Placed { shape, unordered, .. }) => {
            let u = if *unordered { 2 } else { 4 };
            if shape.view[u + 3] > 0 { shape.view[u + 3] } else { crate::resource::element(shape.view[0]).map_or(4, |(b, _)| b as u32) }
        }
        _ => 4,
    }
}

impl Strides {
    fn new(device: &ID3D12Device) -> Result<Strides, String> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_COMBINE,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(SLOT_STRIDES_BYTES),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation; committed memory starts zeroed.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }.map_err(|e| e.to_string())?;
        let resource = made.ok_or("no strides table")?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: mapped once for its life.
        unsafe { resource.Map(0, None, Some(&mut mapped)) }.map_err(|e| e.to_string())?;
        Ok(Strides { resource, mapped: mapped.cast() })
    }

    /// Slot `i`'s stride, title address and size (zeros for no buffer).
    fn set(&self, i: u32, range: Option<(u64, u64)>, stride: u32) {
        if i >= SLOT_STRIDES_COUNT {
            return;
        }
        let (address, size) = range.unwrap_or((0, 0));
        let stride = if range.is_some() { stride } else { 0 };
        // SAFETY: inside the table (three arrays of SLOT_STRIDES_COUNT).
        unsafe {
            self.mapped.add(i as usize * 4).cast::<u32>().write_unaligned(stride);
            self.mapped.add(VIEW_ADDRESSES as usize + i as usize * 8).cast::<u64>().write_unaligned(address);
            self.mapped.add(VIEW_SIZES as usize + i as usize * 4).cast::<u32>().write_unaligned(size.min(u64::from(u32::MAX)) as u32);
        }
    }
}

// ------------------------------------------------------------ nulls and staging

fn null_view(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
    };
    // SAFETY: a null view into a slot of ours.
    unsafe { device.CreateShaderResourceView(None, Some(&desc), at) };
}

fn null_raw(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: 1, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() } },
    };
    // SAFETY: as above.
    unsafe { device.CreateShaderResourceView(None, Some(&desc), at) };
}

fn null_cbv(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: as above.
    unsafe { device.CreateConstantBufferView(Some(&D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: 0, SizeInBytes: 0 }), at) };
}

fn null_sampler(device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let desc = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    // SAFETY: as above.
    unsafe { device.CreateSampler(&desc, at) };
}

/// A null view of the kind and dimension the title described (a null 2D
/// view where a shader reads a buffer is a mismatch the card may not
/// survive).
fn null_like(device: &ID3D12Device, unordered: bool, words: &[u32; 10], at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: null views into a slot of ours.
    unsafe {
        if unordered {
            let dimension = if words[1] == 0 { 1 } else { words[1] };
            let mut desc = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: DXGI_FORMAT_R32_UINT, ViewDimension: D3D12_UAV_DIMENSION(dimension as i32), ..Default::default() };
            if dimension == 1 {
                desc.Anonymous.Buffer = D3D12_BUFFER_UAV { NumElements: 1, ..Default::default() };
            }
            device.CreateUnorderedAccessView(None, None, Some(&desc), at);
        } else if words[1] == 1 {
            null_raw(device, at);
        } else if (2..=10).contains(&words[1]) {
            let mut desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION(words[1] as i32),
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                ..Default::default()
            };
            // One level (the unions' first word is the first mip, the second
            // the levels, for every texture dimension).
            desc.Anonymous.Texture2D = D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() };
            if matches!(words[1], 3 | 5 | 7 | 10) {
                desc.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MipLevels: 1, ArraySize: 1, ..Default::default() };
            }
            if words[1] == 6 {
                desc.Anonymous.Texture2DMS = D3D12_TEX2DMS_SRV::default();
            }
            device.CreateShaderResourceView(None, Some(&desc), at);
        } else {
            null_view(device, at);
        }
    }
}

/// Whether `bytes` from title address `at` lie inside `copy`. A buffer
/// view past its buffer's end makes the runtime remove the device (the new
/// engine's first run, 2026-12-08: a placed view ran 236 KiB past the end
/// of a 4 MiB window); one that does not fit is made null and counted.
fn inside(copy: &Copy, at: u64, bytes: u64) -> bool {
    let ok = at >= copy.start && at.checked_add(bytes).is_some_and(|end| end <= copy.start + copy.len);
    if !ok {
        OUTSIDE.fetch_add(1, Relaxed);
        crate::watch::faults::note(crate::watch::faults::Fault::DrawDropped);
    }
    ok
}

static OUTSIDE: AtomicU64 = AtomicU64::new(0);

/// Buffer views made null because they ran past their host copy.
pub(crate) fn outside_views() -> u64 {
    OUTSIDE.load(Relaxed)
}

/// A raw view of `bytes` of `copy` from title address `first_byte`.
fn raw_view(device: &ID3D12Device, copy: &Copy, first_byte: u64, bytes: u64, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    if !inside(copy, first_byte, bytes.max(4)) {
        null_view(device, at);
        return;
    }
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV { FirstElement: (first_byte - copy.start) / 4, NumElements: (bytes / 4).max(1) as u32, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAG_RAW },
        },
    };
    // SAFETY: a view inside the copy, into a slot of ours.
    unsafe { device.CreateShaderResourceView(copy.target(), Some(&desc), at) };
}

/// This thread's CPU-only staging slots (views, samplers, twins), where
/// each descriptor is made before it is copied into a visible heap.
struct Staging {
    #[allow(dead_code)]
    views: ID3D12DescriptorHeap,
    #[allow(dead_code)]
    samplers: ID3D12DescriptorHeap,
    view: D3D12_CPU_DESCRIPTOR_HANDLE,
    twin: D3D12_CPU_DESCRIPTOR_HANDLE,
    sampler: D3D12_CPU_DESCRIPTOR_HANDLE,
}

thread_local! {
    static STAGING: Option<Staging> = make_staging();
}

fn make_staging() -> Option<Staging> {
    let device = &crate::host::host()?.device;
    // SAFETY: plain creation; CPU-only heaps of this thread.
    unsafe {
        let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 2, ..Default::default() }).ok()?;
        let samplers: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, NumDescriptors: 1, ..Default::default() }).ok()?;
        let view = views.GetCPUDescriptorHandleForHeapStart();
        let twin = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: view.ptr + device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize };
        let sampler = samplers.GetCPUDescriptorHandleForHeapStart();
        Some(Staging { views, samplers, view, twin, sampler })
    }
}

fn staging(sampler: bool) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    STAGING.with(|s| s.as_ref().map_or(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: 0 }, |s| if sampler { s.sampler } else { s.view }))
}

fn staging_twin() -> D3D12_CPU_DESCRIPTOR_HANDLE {
    STAGING.with(|s| s.as_ref().map_or(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: 0 }, |s| s.twin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_views_take_r32_typeless() {
        assert!(raw_format_ok(39));
        assert!(raw_format_ok(0));
        assert!(!raw_format_ok(41));
    }

    #[test]
    fn views_name_their_first_level() {
        let view = |dimension: u32, first: u32| {
            let mut w = [0u32; 10];
            w[1] = dimension;
            w[4] = first;
            w
        };
        // 2D, 2D array, cube and 3D views start at MostDetailedMip.
        for d in [4, 5, 8, 9] {
            assert_eq!(first_level(Some(&view(d, 3))), 3, "dimension {d}");
        }
        // Buffers and multisampled views have no levels; no description:
        // the whole texture.
        assert_eq!(first_level(Some(&view(1, 3))), 0);
        assert_eq!(first_level(Some(&view(6, 3))), 0);
        assert_eq!(first_level(None), 0);
    }

    #[test]
    fn changes_move_the_epoch_once_a_present() {
        presented();
        let start = EPOCH.load(Relaxed);
        presented();
        assert_eq!(EPOCH.load(Relaxed), start, "no change, no new epoch");
        changed();
        changed();
        assert_eq!(EPOCH.load(Relaxed), start, "changes wait for the present");
        presented();
        assert_eq!(EPOCH.load(Relaxed), start + 1, "many changes, one epoch");
    }

    #[test]
    fn marks_come_back_once_in_order() {
        let m = Marks::new(200);
        m.mark(130, 3);
        m.mark(2, 1);
        m.mark(199, 5);
        assert_eq!(m.take(), [2, 130, 131, 132, 199]);
        assert!(m.take().is_empty());
    }

    #[test]
    fn view_formats_fit_their_copies() {
        // A typed copy: its own format, whatever the view says.
        assert_eq!(srv_format(29, 28, false), 28);
        // A typeless depth copy: the view's colour reading of it.
        assert_eq!(srv_format(41, 39, false), 41);
        assert_eq!(srv_format(0, 39, false), 41);
        // Console 16-bit depth viewed: the 24-bit stand-in's colour view.
        assert_eq!(srv_format(118, 44, false), 46);
        // sRGB written as unordered access: linear.
        assert_eq!(srv_format(29, 27, true), 28);
    }
}
