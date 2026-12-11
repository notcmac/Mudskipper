//! Detours of the title's own functions, from the per-build table
//! (`mudskipper_game::hooks`), each keeping the function as it was
//! (`mudskipper_loader::detour`). Placed before the title runs, only for a
//! build the table knows and only for what a switch asks.
//!
//! Today: the write-combined heap's events (`MUD_FINALS`,
//! `mudskipper_gpu::wcheap`) and the streaming pager's placements and
//! releases (`MUD_STREAMED_FINAL`, `mudskipper_gpu::streamed`); also, from
//! their own modules, the fed heap's (`MUD_HEAP_FEED`, `crate::heap_events`)
//! and the live FSR profile's (`MUD_LIVE_UPSCALER`, `crate::live_upscaler`).
//! Ported from
//! larp (cnf-amd 2026.12.05-amd-4.2, `apps/larp/src/hooks.rs`
//! `wcheap_final` and `streamed_final`, `apps/larp/src/pieces.rs`
//! `create`/`lock`, GPL-3.0-or-later), with one change: larp replaces
//! `gbuf_create_resource`, `tex_lock` and the pager's write-back walk with
//! its own (its pager's pieces); here every one is a detour that calls the
//! title's own, so the title's pager stays as it is. With `MUD_PAGER=1` the
//! pager itself is replaced first (`crate::pager`, all or none), and then
//! its placement tells the streamed chunks in place of the detour.

use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_game::hooks::Function;
use mudskipper_hle::{streamed, wcheap};

/// The functions as they were (each detour's way back).
static RELEASE_PARTS: AtomicUsize = AtomicUsize::new(0);
static TEX_UNLOCK: AtomicUsize = AtomicUsize::new(0);
static RING_FILL: AtomicUsize = AtomicUsize::new(0);
static TEX_LOCK: AtomicUsize = AtomicUsize::new(0);
static CREATE: AtomicUsize = AtomicUsize::new(0);
static TAKEN_RINGS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// A title buffer's fields the write-combined heap's events need
/// (`rage_gpu_buffer`: +8 the count, +0xC the stride's low 12 bits, +0xE the
/// bind, +0x10 mem_flags, +0x18 the memory).
///
/// # Safety
/// `resource` is a resource object the title passed to one of its
/// functions, alive for the call.
unsafe fn resource_at(resource: *const u8) -> wcheap::Resource {
    // SAFETY: by the contract, the object's header.
    unsafe {
        let count = resource.add(8).cast::<u32>().read_unaligned() as usize;
        let stride = (resource.add(0xC).cast::<u16>().read_unaligned() & 0xFFF) as usize;
        wcheap::Resource {
            mem_flags: resource.add(0x10).cast::<u16>().read_unaligned(),
            bind: resource.add(0xE).cast::<u16>().read_unaligned(),
            memory: resource.add(0x18).cast::<u64>().read_unaligned() as usize,
            len: count * stride,
        }
    }
}

/// A title lock as it is now (`rage_tex_lock`: ptr +0, size +0x18 (four
/// bytes), resource +0x30, mode +0x3C).
///
/// # Safety
/// `lock` is a lock the title passed to one of its functions, alive for the
/// call; its resource, if not null, is alive too.
unsafe fn lock_at(lock: *const u8) -> wcheap::Lock {
    // SAFETY: by the contract, the lock's 64 bytes and its resource.
    unsafe {
        let resource = lock.add(0x30).cast::<u64>().read_unaligned() as *const u8;
        wcheap::Lock {
            ptr: lock.cast::<u64>().read_unaligned() as usize,
            size: lock.add(0x18).cast::<u32>().read_unaligned() as usize,
            mode: lock.add(0x3C).read(),
            resource: (!resource.is_null()).then(|| resource_at(resource)),
        }
    }
}

/// The function as it was, behind `original`.
///
/// # Safety
/// `original` was set by the detour of a function of signature `F`.
unsafe fn was<F: Copy>(original: &AtomicUsize) -> F {
    let at = original.load(Ordering::Acquire);
    // SAFETY: by the contract, a function pointer of that signature.
    unsafe { std::mem::transmute_copy(&at) }
}

/// In place of `gbuf_create_resource(buf, init) -> byte`: the creation's
/// event (`init`: +0 a source, +8 its bytes, +0x10 memory to make the
/// buffer at), the function, then what it made.
extern "system" fn create(buf: *mut u8, init: *const u8) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let original: extern "system" fn(*mut u8, *const u8) -> u64 = unsafe { was(&CREATE) };
    // SAFETY: the init the title passed, alive for this call, if not null.
    let (allocates, data) = if init.is_null() {
        (true, false)
    } else {
        unsafe { (init.add(0x10).cast::<u64>().read_unaligned() == 0, init.cast::<u64>().read_unaligned() != 0) }
    };
    // SAFETY: the buffer the title passed; its bind and mem_flags are set
    // before the call.
    let before = unsafe { resource_at(buf) };
    wcheap::creating(before.bind, before.mem_flags, allocates, data);
    let result = original(buf, init);
    let ok = result & 0xFF != 0;
    if ok && allocates {
        // SAFETY: as above, now made.
        wcheap::created(unsafe { resource_at(buf) }, data);
    }
    wcheap::create_ended(ok);
    result
}

/// In place of `tex_lock(lock) -> byte`: the function, then a lock that
/// succeeded is told (before the title has its pointer).
extern "system" fn tex_locked(lock: *mut u8) -> u64 {
    // SAFETY: the function as it was, one argument.
    let original: extern "system" fn(*mut u8) -> u64 = unsafe { was(&TEX_LOCK) };
    let result = original(lock);
    if result & 0xFF != 0 {
        // SAFETY: the lock the title passed, alive for this call.
        wcheap::locked(unsafe { lock_at(lock) });
    }
    result
}

/// In place of `tex_unlock(lock)`: the end of the write window is told,
/// then the function runs.
extern "system" fn tex_unlocking(lock: *mut u8) -> u64 {
    // SAFETY: the function as it was, one argument.
    let original: extern "system" fn(*mut u8) -> u64 = unsafe { was(&TEX_UNLOCK) };
    // SAFETY: the lock the title passed, alive for this call.
    wcheap::unlocking(unsafe { lock_at(lock) });
    original(lock)
}

/// In place of `gbuf_ring_fill(ring, flags, factory) -> bool`: the buffers
/// created while it runs on this thread are ring members.
extern "system" fn ring_filled(ring: *mut u8, flags: u32, factory: *const u8) -> u64 {
    // SAFETY: the function as it was, three arguments.
    let original: extern "system" fn(*mut u8, u32, *const u8) -> u64 = unsafe { was(&RING_FILL) };
    wcheap::ring_filling(true);
    let result = original(ring, flags, factory);
    wcheap::ring_filling(false);
    result
}

/// In place of function `N` of those that make rings whose members are
/// taken (at most three arguments; the four argument registers are passed
/// as found): the ring members made while it runs on this thread are the
/// GPU's.
extern "system" fn taken_rings_made<const N: usize>(a: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { was(&TAKEN_RINGS[N]) };
    wcheap::taken_rings_making(true);
    let result = original(a, b, c, d);
    wcheap::taken_rings_making(false);
    result
}

/// In place of `gbuf_release_parts(parts)`: the buffer's memory is told
/// released (+0x18 the memory, +0x10 cpu_kind), then the function gives it
/// back.
extern "system" fn buffer_parts_released(parts: *const u8) -> u64 {
    // SAFETY: the function as it was, one argument.
    let original: extern "system" fn(*const u8) -> u64 = unsafe { was(&RELEASE_PARTS) };
    // SAFETY: the parts record the title passed, alive for this call.
    let (memory, cpu_kind) = unsafe { (parts.add(0x18).cast::<u64>().read_unaligned() as usize, parts.add(0x10).read()) };
    wcheap::released(memory, cpu_kind);
    original(parts)
}

/// Whether the image at `base` holds each function's entry bytes.
///
/// # Safety
/// The image is mapped at `base` and `size` long.
pub(crate) unsafe fn all_match(base: usize, size: usize, functions: &[(&str, &Function)]) -> Result<(), String> {
    for (name, f) in functions {
        if f.rva + f.entry.len() > size {
            return Err(format!("{name} at title+{:#x} lies outside the image", f.rva));
        }
        // SAFETY: inside the mapped image, by the contract.
        let there = unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) };
        if there != f.entry {
            return Err(format!("{name} at title+{:#x} is not the code the hook was written for", f.rva));
        }
    }
    Ok(())
}

/// Places the write-combined heap's detours (`MUD_FINALS`) in the image at
/// `base` (`size` bytes) of the build `hash`: all of them or, where a
/// function is not as the table says, none, with one line. The ends go in
/// first (the release, the unlock: without them a range would stay final
/// over memory handed to another owner or written again), then the ring
/// fill (without it a ring member could not be told from a buffer the GPU
/// is given), the taken rings' makers, the lock, and the creation last.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub unsafe fn install(hash: &str, base: usize, size: usize) {
    // The layer's allocator in the pager's place (`MUD_PAGER=1`; unset,
    // nothing; on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1): first, so that the streamed chunks' detours below leave its
    // placement, which it replaces, to it.
    if mudskipper_hle::pager::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::pager::install(hash, base, size) };
    }
    // (Readback objects, `MUD_READBACK_EVENTS`, the GPU's buffers without
    // final ranges, `MUD_HOME_GPU`, and the census, `MUD_HOME_CENSUS`, are
    // told by the same detours; without `MUD_FINALS` nothing is made final.)
    if wcheap::detours_wanted() {
        // SAFETY: by the contract.
        unsafe { install_wcheap(hash, base, size) };
    }
    if mudskipper_hle::wcdemand::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::wcdemand::install(hash, base, size) };
    }
    if crate::tablefill::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::tablefill::install(hash, base, size) };
    }
    if mudskipper_hle::rootsize::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::rootsize::install(hash, base, size) };
    }
    if mudskipper_hle::slotfree::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::rootsize::install_slot_hold(hash, base, size) };
    }
    if streamed::on() {
        // SAFETY: by the contract.
        unsafe { install_streamed(hash, base, size) };
    }
    if mudskipper_hle::heapfeed::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::heap_events::install(hash, base, size) };
    }
    if mudskipper_hle::upscale_live::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::live_upscaler::install(hash, base, size) };
    }
    // NVIDIA Reflex (`MUD_REFLEX`, off by default; U8, 2026-12-07): after
    // the heap events and the live upscaler, whose flip and token detours
    // it shares. The latency's times (`MUD_LATENCY`, off by default) take
    // the same places.
    if mudskipper_hle::reflex::wanted() || mudskipper_hle::latency::chain_on() {
        // SAFETY: by the contract.
        unsafe { crate::reflex_hooks::install(hash, base, size) };
    }
    if mudskipper_hle::firstperson::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::firstperson::install(hash, base, size) };
    }
    if crate::rainrange::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::rainrange::install(hash, base, size) };
    }
    if mudskipper_hle::texdistance::wanted() {
        // SAFETY: by the contract.
        unsafe { crate::texdistance::install(hash, base, size) };
    }
    if mudskipper_hle::rt_hooks::on() {
        // Host ray tracing (MUD_RT_HOST=1, AMD cards): the structure
        // builder's four imports and its memory's two functions, all or none.
        let targets = mudskipper_game::hooks::hooks(hash).and_then(|h| {
            let entry = |f: Function| mudskipper_hle::rt_hooks::Entry { rva: f.rva, entry: f.entry, rip_relative: f.rip_relative };
            Some(mudskipper_hle::rt_hooks::Targets { alloc: entry(h.bvh_alloc?), free: entry(h.bvh_free?), arena: h.bvh_arena? })
        });
        // SAFETY: by the contract; the imports are bound before this runs.
        unsafe { mudskipper_hle::rt_hooks::install(targets, base, size) };
    }
    // The F11 mod menu's call-in (2026-12-11, larp's mod menu ported at the
    // user's request: "include the updated f1, f2, f3, f4, f5 menu and all
    // that jazz we have in nvidia and amd larp"): the title's settings
    // update condition, asked every frame on its update thread, calls the
    // mod menu's update first, as larp's own detour of it does. Placed for
    // every run, as larp's is (the menu is on by default there too); a build
    // the table does not know gets none, and the menu then offers nothing.
    // Before the map's hooks, which serve its waypoint.
    #[cfg(target_arch = "x86_64")]
    {
        let needs_update = mudskipper_game::hooks::hooks(hash).and_then(|h| h.settings.as_ref()).map(|m| (m.needs_update.rva, m.needs_update.entry));
        // SAFETY: by the contract; the entry's bytes are compared first.
        unsafe { mudskipper_hle::mod_cheats::install(base, needs_update) };
    }
    // From larp: the vehicle camera held (MUD_NO_AUTO_CENTER=1; on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1), the
    // mouse on the world map (MUD_MAP_MOUSE=1), the 1:1 mouse camera
    // (MUD_MOUSE_RAW=1). Each asks its own switch and compares the title's
    // bytes before it writes.
    // SAFETY: by the contract.
    unsafe {
        mudskipper_hle::vehicle::install(hash, base);
        mudskipper_hle::mapmouse::install(base);
        mudskipper_hle::mousehook::install(base);
    }
}

/// The write-combined heap's detours (`MUD_FINALS`), as [`install`] says.
///
/// # Safety
/// As [`install`].
unsafe fn install_wcheap(hash: &str, base: usize, size: usize) {
    let found = mudskipper_game::hooks::hooks(hash);
    let (Some(writes), Some(pieces)) = (found.and_then(|h| h.wcheap), found.and_then(|h| h.pieces)) else {
        println!("final ranges: off, no hooks for this build of the title (MUD_FINALS)");
        tracing::warn!("final ranges (MUD_FINALS): off, no hooks for this build of the title");
        return;
    };
    let ring_makers = ["sub_145D158A0", "gbuf_rtobj_create_instance_rings_q", "gbuf_ring_create_rw_uav3_q", "gbuf_ring_1498FB580_create"];
    let mut functions: Vec<(&str, &Function, usize, &AtomicUsize)> = vec![
        ("gbuf_release_parts", &writes.release, buffer_parts_released as *const () as usize, &RELEASE_PARTS),
        ("tex_unlock", &writes.unlock, tex_unlocking as *const () as usize, &TEX_UNLOCK),
        ("gbuf_ring_fill", &writes.ring_fill, ring_filled as *const () as usize, &RING_FILL),
    ];
    let makers = [
        taken_rings_made::<0> as *const () as usize,
        taken_rings_made::<1> as *const () as usize,
        taken_rings_made::<2> as *const () as usize,
        taken_rings_made::<3> as *const () as usize,
    ];
    for (i, f) in writes.taken_rings.iter().enumerate() {
        functions.push((ring_makers[i], f, makers[i], &TAKEN_RINGS[i]));
    }
    functions.push(("tex_lock", &pieces.lock, tex_locked as *const () as usize, &TEX_LOCK));
    functions.push(("gbuf_create_resource", &pieces.create, create as *const () as usize, &CREATE));
    let names: Vec<(&str, &Function)> = functions.iter().map(|(n, f, _, _)| (*n, *f)).collect();
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { all_match(base, size, &names) } {
        println!("final ranges: off, {why} (MUD_FINALS)");
        tracing::warn!("final ranges (MUD_FINALS): off, nothing placed: {why}");
        return;
    }
    for (name, f, hook, original) in functions {
        // SAFETY: the table is for this exact image (its hash, and every
        // entry compared above), mapped at `base`, and no title code runs
        // yet; each hook has its function's signature.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // (Compared above: only a page that cannot be made writable, or no
            // room near the image, gets here. The ends went in first, so what
            // is placed makes nothing final without what follows it.)
            println!("final ranges: {name} at title+{:#x} not placed: {e}; the rest is not placed (MUD_FINALS)", f.rva);
            tracing::warn!("final ranges (MUD_FINALS): {name} at title+{:#x} not placed: {e}; the rest is not placed", f.rva);
            return;
        }
    }
    println!("final ranges: on, the write-combined heap's {} title functions detoured (MUD_FINALS)", names.len());
    tracing::info!(functions = names.len(), "final ranges (MUD_FINALS): the write-combined heap's title functions detoured");
}

// ----- Streamed chunks (`MUD_STREAMED_FINAL`) -----

/// The functions as they were, and the image addresses of the title's
/// globals for the pager's windows (A's base, their size, B's base).
static PLACE: AtomicUsize = AtomicUsize::new(0);
static CHUNK_RELEASE: AtomicUsize = AtomicUsize::new(0);
static MAP_RELEASE: AtomicUsize = AtomicUsize::new(0);
static VERTEX_FILLS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static WINDOW_GLOBALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// Every streamed chunks' detour is in (`install_streamed`): with the
/// pager's replacement (`MUD_PAGER`) its placement tells them from then on.
static STREAMED_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The pager's windows as the title's globals hold them now.
fn pager_windows() -> streamed::Windows {
    // SAFETY: the title's globals, eight bytes each, in its mapped image
    // (their addresses were stored before any detour could run).
    let read = |i: usize| unsafe { (WINDOW_GLOBALS[i].load(Ordering::Relaxed) as *const usize).read_volatile() };
    streamed::Windows { cpu: read(0), size: read(1), gpu: read(2) }
}

/// The physical chunks of a resource map as the title lays it out: counts
/// of virtual and physical chunks at +0 and +1, chunks of 24 bytes
/// `{source, destination, size}` from +16, the physical ones after the
/// virtual ones; (destination, size) of each.
///
/// # Safety
/// `map` is a resource map the title passed to one of its functions, alive
/// for the call.
unsafe fn physical_chunks(map: *const u8) -> Vec<(usize, usize)> {
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (virtuals..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(16 + 24 * i).cast::<u64>();
                (chunk.add(1).read_unaligned() as usize, chunk.add(2).read_unaligned() as usize)
            })
            .collect()
    }
}

/// In place of `xmem_pager_writeback_ranges_if_unaliased_q(map)`: the
/// function as it was (on the console a write-back of the chunks' cache
/// lines when the windows are one), then the map's physical chunks are
/// final. Its result register is passed back as it comes.
extern "system" fn chunks_placed(map: *const u8) -> u64 {
    // SAFETY: the function as it was, one argument.
    let original: extern "system" fn(*const u8) -> u64 = unsafe { was(&PLACE) };
    let result = original(map);
    // SAFETY: the map the title passed, alive for this call.
    let chunks = unsafe { physical_chunks(map) };
    streamed::placed(pager_windows(), &chunks);
    result
}

/// The map's physical chunks are final, from the pager's replacement of the
/// placement (`crate::pager`, `MUD_PAGER`): as [`chunks_placed`] says once
/// the streamed chunks' detours are all in; nothing before or without them.
pub(crate) fn pager_chunks_placed(map: *const u8) {
    if !STREAMED_PLACED.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: the map the title passed, alive for this call.
    let chunks = unsafe { physical_chunks(map) };
    streamed::placed(pager_windows(), &chunks);
}

/// In place of `xmem_stream_free_single_chunk_q(address, size,
/// is_physical)`: a physical chunk stops being final, then the function
/// gives it back (from then on it can be handed out again).
extern "system" fn chunk_released(address: u64, size: u64, is_physical: u64) -> u64 {
    // SAFETY: the function as it was, three arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 = unsafe { was(&CHUNK_RELEASE) };
    // A byte, in the low byte of its register.
    if is_physical & 0xff != 0 {
        streamed::released(pager_windows(), address as usize, size as usize, streamed::Release::Chunk);
    }
    original(address, size, is_physical)
}

/// In place of `xmem_resource_map_release_q(manager, map)`: the map's
/// physical chunks that go back other than through
/// `xmem_stream_free_single_chunk_q` (under 0x801 bytes, to the tiny slab;
/// all of a map with a page count at +2) stop being final, then the
/// function releases the map.
extern "system" fn map_released(manager: usize, map: *const u8) -> u64 {
    // SAFETY: the function as it was, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 = unsafe { was(&MAP_RELEASE) };
    // SAFETY: the map the title passed, alive for this call.
    let (whole, chunks) = unsafe { (map.add(2).cast::<u16>().read_unaligned() != 0, physical_chunks(map)) };
    let windows = pager_windows();
    for (address, size) in chunks {
        if address != 0 && (whole || size < 0x801) {
            streamed::released(windows, address, size, streamed::Release::InMap);
        }
    }
    original(manager, map)
}

/// The vertex buffer of the editor copy `owner` shows now (+32 the copy,
/// null if none was made; the copy's vertex buffer object at +32): its
/// memory and bytes, (0, 0) without one.
///
/// # Safety
/// `owner` is the owner the title passed to a fill, alive for the call.
unsafe fn vertex_copy_of(owner: u64) -> (usize, usize) {
    // SAFETY: by the contract; the copy keeps its buffer object alive.
    unsafe {
        let copy = (owner as *const u8).add(32).cast::<usize>().read_unaligned();
        let buffer = if copy == 0 { 0 } else { (copy as *const u8).add(32).cast::<usize>().read_unaligned() };
        if buffer == 0 {
            (0, 0)
        } else {
            let buffer = resource_at(buffer as *const u8);
            (buffer.memory, buffer.len)
        }
    }
}

/// In place of one of the three functions that write the vertices of a
/// vertex-buffer editor copy (`fn(owner, ...)`, at most four integer
/// arguments): what is final under the copy it shows ends, before the
/// function (its copy then) and after it (the copy it made), and the
/// function runs between; its `rax` is passed back as it comes.
fn vertex_copy_filled<const N: usize>(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { was(&VERTEX_FILLS[N]) };
    let windows = pager_windows();
    // SAFETY: the owner the title passed, alive for this call.
    let (memory, len) = unsafe { vertex_copy_of(owner) };
    streamed::filling(windows, memory, len);
    let result = original(owner, b, c, d);
    // SAFETY: as above.
    let (memory, len) = unsafe { vertex_copy_of(owner) };
    streamed::filling(windows, memory, len);
    result
}

extern "system" fn vertex_copy_filled_0(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<0>(owner, b, c, d)
}

extern "system" fn vertex_copy_filled_1(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<1>(owner, b, c, d)
}

extern "system" fn vertex_copy_filled_2(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<2>(owner, b, c, d)
}

/// The streaming pager's detours (`MUD_STREAMED_FINAL`): all of them or,
/// where a function is not as the table says, none, with one line. The
/// fills and the releases go in first (without them a range would stay
/// final under the title's writes or over memory handed out again), the
/// placement last.
///
/// # Safety
/// As [`install`].
unsafe fn install_streamed(hash: &str, base: usize, size: usize) {
    let Some(chunks) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.streamed) else {
        println!("streamed chunks final: off, no hooks for this build of the title (MUD_STREAMED_FINAL)");
        tracing::warn!("streamed chunks final (MUD_STREAMED_FINAL): off, no hooks for this build of the title");
        return;
    };
    if [chunks.window_a, chunks.window_size, chunks.window_b].iter().any(|&rva| rva + 8 > size) {
        println!("streamed chunks final: off, the pager's windows lie outside the image (MUD_STREAMED_FINAL)");
        tracing::warn!("streamed chunks final (MUD_STREAMED_FINAL): off, the pager's windows lie outside the image");
        return;
    }
    for (slot, rva) in WINDOW_GLOBALS.iter().zip([chunks.window_a, chunks.window_size, chunks.window_b]) {
        slot.store(base + rva, Ordering::Relaxed);
    }
    let fills = ["gbuf_vertex_copy_fill_q", "gbuf_vertex_copy_fill_from_editor_q", "gbuf_vertex_copy_fill_b_q"];
    let fill_hooks = [
        vertex_copy_filled_0 as *const () as usize,
        vertex_copy_filled_1 as *const () as usize,
        vertex_copy_filled_2 as *const () as usize,
    ];
    let mut functions: Vec<(&str, &Function, usize, &AtomicUsize)> = Vec::new();
    for i in 0..3 {
        functions.push((fills[i], &chunks.vertex_copy_fills[i], fill_hooks[i], &VERTEX_FILLS[i]));
    }
    functions.push(("xmem_stream_free_single_chunk_q", &chunks.release, chunk_released as *const () as usize, &CHUNK_RELEASE));
    functions.push(("xmem_resource_map_release_q", &chunks.release_map, map_released as *const () as usize, &MAP_RELEASE));
    // With the pager's replacement (`MUD_PAGER`) the placement is replaced
    // already and tells the chunks itself ([`pager_chunks_placed`]).
    if !crate::pager::placed() {
        functions.push(("xmem_pager_writeback_ranges_if_unaliased_q", &chunks.place, chunks_placed as *const () as usize, &PLACE));
    }
    let names: Vec<(&str, &Function)> = functions.iter().map(|(n, f, _, _)| (*n, *f)).collect();
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { all_match(base, size, &names) } {
        println!("streamed chunks final: off, {why} (MUD_STREAMED_FINAL)");
        tracing::warn!("streamed chunks final (MUD_STREAMED_FINAL): off, nothing placed: {why}");
        return;
    }
    for (name, f, hook, original) in functions {
        // SAFETY: the table is for this exact image (its hash, and every
        // entry compared above), mapped at `base`, and no title code runs
        // yet; each hook has its function's signature.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // (The fills and releases went in first: what is placed makes
            // nothing final without the placement.)
            println!("streamed chunks final: {name} at title+{:#x} not placed: {e}; the rest is not placed (MUD_STREAMED_FINAL)", f.rva);
            tracing::warn!(
                "streamed chunks final (MUD_STREAMED_FINAL): {name} at title+{:#x} not placed: {e}; the rest is not placed",
                f.rva
            );
            return;
        }
    }
    STREAMED_PLACED.store(true, Ordering::Release);
    println!("streamed chunks final: on, the streaming pager's {} title functions detoured (MUD_STREAMED_FINAL)", names.len());
    tracing::info!(functions = names.len(), "streamed chunks final (MUD_STREAMED_FINAL): the streaming pager's title functions detoured");
}

#[cfg(test)]
mod tests {
    use mudskipper_game::hooks::Function;

    #[test]
    fn other_code_places_nothing() {
        let code = [0x41u8, 0x57, 0x41, 0x56, 0x56, 0xC3, 0x90, 0x90];
        let base = code.as_ptr() as usize;
        let good = Function { rva: 0, entry: &[0x41, 0x57, 0x41, 0x56, 0x56], rip_relative: &[] };
        let other = Function { rva: 0, entry: &[0x41, 0x57, 0x41, 0x56, 0x57], rip_relative: &[] };
        let past = Function { rva: 6, entry: &[0x90, 0x90, 0x90], rip_relative: &[] };
        // SAFETY: the "image" is `code`, mapped and `code.len()` long.
        unsafe {
            assert!(super::all_match(base, code.len(), &[("good", &good)]).is_ok());
            assert!(super::all_match(base, code.len(), &[("good", &good), ("other", &other)]).is_err());
            assert!(super::all_match(base, code.len(), &[("past", &past)]).is_err());
        }
    }

    #[test]
    fn the_table_has_every_function_for_the_known_build() {
        let hooks = mudskipper_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap();
        assert!(hooks.wcheap.is_some() && hooks.pieces.is_some());
        let streamed = hooks.streamed.unwrap();
        // The placement's entry moves a RIP-relative load: its displacement
        // is inside the entry.
        assert!(streamed.place.rip_relative.iter().all(|&at| at + 4 <= streamed.place.entry.len()));
        // The fed heap's 17 (MUD_HEAP_FEED): all in the table, at different
        // places, each with entry bytes to compare.
        let e = hooks.heap_events.unwrap();
        let all = [
            &e.enqueue_lists, &e.enqueue_batch, &e.discard_batch, &e.kick, &e.end_phase_submit, &e.kick_async, &e.flip, &e.writeback,
            &e.material_create, &e.material_set_param, &e.material_copy_param, &e.material_set_texture, &e.material_rebuild_textures,
            &e.material_bind, &e.record_rebuild, &e.drawpacket_build, &e.view_finish,
        ];
        let mut rvas: Vec<usize> = all.iter().map(|f| f.rva).collect();
        rvas.sort_unstable();
        rvas.dedup();
        assert_eq!(rvas.len(), 17);
        assert!(all.iter().all(|f| f.entry.len() >= 5 && f.rip_relative.iter().all(|&at| at + 4 <= f.entry.len())));
    }

    #[test]
    fn a_map_names_its_physical_chunks_after_its_virtual_ones() {
        // One virtual chunk, two physical: {source, destination, size} from +16.
        let mut map = vec![0u8; 16 + 24 * 3];
        map[0] = 1;
        map[1] = 2;
        let chunk = |i: usize, dest: u64, size: u64, map: &mut Vec<u8>| {
            map[16 + 24 * i + 8..16 + 24 * i + 16].copy_from_slice(&dest.to_le_bytes());
            map[16 + 24 * i + 16..16 + 24 * i + 24].copy_from_slice(&size.to_le_bytes());
        };
        chunk(0, 0x1000, 0x10, &mut map);
        chunk(1, 0x2000, 0x20, &mut map);
        chunk(2, 0x3000, 0x30, &mut map);
        // SAFETY: a map of the layout, alive for the call.
        assert_eq!(unsafe { super::physical_chunks(map.as_ptr()) }, [(0x2000, 0x20), (0x3000, 0x30)]);
    }
}
