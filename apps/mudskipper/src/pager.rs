//! The streaming pager's entry points and the mip functions that name its
//! memory, replaced whole by the layer's allocator (`MUD_PAGER`;
//! `mudskipper_hle::pager`). Only with `MUD_PAGER=1` (on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1); without it nothing
//! here is placed and the title's pager runs as it always has.
//!
//! Ported from larp (the larp tree beside Mudskipper, `nvidia/larp`,
//! `apps/larp/src/hooks.rs` `stream_pager` and its replacements;
//! GPL-3.0-or-later). The differences: the arena is [`ARENA_WINDOWS`] times
//! the window (the mip ranges share it with the maps); no range of pieces is
//! reserved beside it (larp's GPU buffers are not ported); the readback's
//! destination has no branch for a texture the card writes (larp's
//! `copyback`, which needs its on-card textures); and the mip functions
//! (`crate::pager_mips`) go in with the pager's, all or none, since a mip
//! range is the arena's memory here.
//!
//! **All or none.** Every entry is compared before the first is written; a
//! build with no table, or an image whose entries are not the code the table
//! names, leaves the title's pager as it is, with one line. A replacement
//! that cannot be written after the compare (a page that cannot be made
//! writable) takes back the ones already written; only one that cannot be
//! taken back stops the run, since hand-outs and releases would then go to
//! two allocators.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use mudskipper_game::hooks::{Function, ReadbackCalls};
use mudskipper_hle::pager::{self, ARENA_WINDOWS};

/// Where the title keeps what the replacements of its pager read: the
/// windows' bases and size, the prereserved window and its size (offsets
/// resolved to addresses), and the functions the readback's destination
/// calls.
struct PagerGlobals {
    window_a: usize,
    window_size: usize,
    window_b: usize,
    prereserved: usize,
    prereserved_size: usize,
    readback: ReadbackCalls,
    base: usize,
}

static PAGER_GLOBALS: OnceLock<PagerGlobals> = OnceLock::new();

fn pager_globals() -> &'static PagerGlobals {
    PAGER_GLOBALS.get().expect("set before the replacements are placed")
}

/// In place of `xmem_pager_init(window_size, pool_size)`: the arena of the
/// layer's allocator, [`ARENA_WINDOWS`] times the window's size (the
/// prereserved window's, which overrides the argument as in the title's
/// code), in the title's window's address range (XMem flags 0x21), not
/// write-watched (guarded by the GPU side instead), published as both
/// windows; no pool, no pool view, no copy queue. 0 if the windows
/// are set already, or the arena cannot be reserved (said).
extern "system" fn pager_init(window_size: u64, _pool_size: u64) -> u64 {
    let g = pager_globals();
    // SAFETY: the title's globals, eight bytes each, in its mapped image.
    let read = |at: usize| unsafe { (at as *const u64).read_volatile() };
    if read(g.window_a) != 0 {
        return 0;
    }
    let (pre, pre_size) = (read(g.prereserved), read(g.prereserved_size));
    let window = if pre != 0 && pre_size != 0 { pre_size } else { window_size } as usize;
    let Some(size) = window.checked_mul(ARENA_WINDOWS) else {
        pager::not_reserved(window);
        return 0;
    };
    const PAGE_READWRITE: u32 = 4;
    // Not write-watched: the GPU side guards it as it guarded the title's
    // page pool (`mudskipper_gpu::arena`).
    let arena = mudskipper_hle::modules::xmem::reserve_unwatched(size, 0x21, PAGE_READWRITE);
    if arena.is_null() {
        pager::not_reserved(size);
        return 0;
    }
    pager::open(arena as usize, size);
    // SAFETY: the title's globals, as above; no title thread reads them
    // before the init returns.
    unsafe {
        (g.window_size as *mut u64).write_volatile(size as u64);
        (g.window_b as *mut u64).write_volatile(arena as u64);
        (g.window_a as *mut u64).write_volatile(arena as u64);
    }
    1
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`.
extern "system" fn pager_alloc_map(_cmds: usize, map: *mut u8) -> u64 {
    // SAFETY: the title's resource map, alive for the call.
    u64::from(unsafe { pager::alloc_map(map) })
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`.
extern "system" fn pager_free_map(_cmds: usize, map: *mut u8) {
    // SAFETY: as above.
    unsafe { pager::free_map(map) }
}

/// In place of `xmem_pager_span_encode(address, size)`: no span of pool
/// pages, so every read names its destination by address.
extern "system" fn pager_span_encode(_address: u64, _size: u64) -> u64 {
    0
}

/// In place of `xmem_pager_writeback_ranges_if_unaliased_q(map)`: with the
/// pager's windows one, the title's function wrote the chunks' cache lines
/// back, the console's concern and not the host's. What stays is the
/// title's point at which the map's physical chunks are final
/// (`MUD_STREAMED_FINAL`, when its detours are in; nothing otherwise). It
/// has no result.
extern "system" fn chunks_placed(map: *const u8) {
    crate::hooks::pager_chunks_placed(map);
}

/// Whether a format's rows are rows of 4x4 blocks: BC1 to BC5, BC6H and BC7
/// (0x46 to 0x54, 0x5E to 0x63) and 121 to 124.
fn block_compressed(format: u32) -> bool {
    (format.wrapping_sub(0x46) as u8) < 0xF || (format.wrapping_sub(0x5E) as u8) < 6 || (format.wrapping_sub(0x79) as u8) < 4
}

/// The readback's row pitch, as the title computes it: bits per element
/// times the width in blocks, in bytes (per row of blocks for a compressed
/// format), on 256 bytes, at least 256; and the shift from rows of pixels
/// to rows of blocks (2 for a compressed format, else 0).
fn readback_pitch(bits: u32, width: u32, format: u32) -> (u32, u32) {
    let shift = u32::from(block_compressed(format)) * 2;
    let row = (bits.wrapping_mul(width) >> ((shift ^ 3) & 31)).wrapping_add(0xFF) & 0xFFFF_FF00;
    (if row >= 0x101 { row } else { 0x100 }, shift)
}

/// In place of `xmem_readback_item_alloc_dest_q(item)` (larp's reading of
/// its disassembly): it sizes the item and says where the CPU reads the
/// texture, as the title's does with two differences. The copy into a block
/// of the general heap is made whenever `tex_readback_copy_wanted_q` says so
/// (the title's test that window A is not window B is gone: the card's
/// memory is apart from the processor's here, always); and the texture's
/// address is taken as it is (the title moved one in window B into window A;
/// the arena is both windows).
///
/// The item (`rage_tex_readback_item`): +8 its descriptor (width +8, height
/// +0xA, depth +0xC, dimension +0xE, format +0xF), +0x18 the CPU's source,
/// +0x24 the size, +0x30 the texture, +0x38 the getter, +0x40 the mip
/// (eight bytes copied), +0x48 the kind, +0x50 the copy's destination,
/// +0x58 the row pitch. The texture (`rage_gpu_resource`): +8 the count,
/// +0xC the stride (low 12 bits), +0xE the bind flags, +0x10 the memory
/// flags, +0x18 the memory, +0x20 the resource, +0x30 the attribute list,
/// +0x38 its descriptor, whose byte +0xC (+0x44) holds the flags.
extern "system" fn readback_dest(item: *mut u8) -> u64 {
    let g = pager_globals();
    let calls = &g.readback;
    let at = |rva: usize| g.base + rva;
    // SAFETY: the title's functions at their offsets in this build, with
    // the signatures read in their disassembly.
    let (substitute, blocks, bits, getter, set_getter, copy_wanted, new16, plain_size) = unsafe {
        (
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(at(calls.substitute)),
            std::mem::transmute::<usize, extern "system" fn(u32, u32, u32) -> u32>(at(calls.blocks)),
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(at(calls.bits)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8) -> usize>(at(calls.getter)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8, usize)>(at(calls.set_getter)),
            std::mem::transmute::<usize, extern "system" fn(usize, u8) -> u64>(at(calls.copy_wanted)),
            std::mem::transmute::<usize, extern "system" fn(u64) -> u64>(at(calls.new16)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8) -> u32>(at(calls.plain_size)),
        )
    };
    // SAFETY: the item the title passed and its texture, alive for the call,
    // at the offsets above.
    unsafe {
        let mut format = u32::from(item.add(0xF).read());
        if (format <= 0x37 && (0x0080_0100_0010_0000u64 >> format) & 1 != 0) || format == 0x76 {
            format = substitute(format);
            item.add(0xF).write(format as u8);
        }
        let texture = item.add(0x30).cast::<*mut u8>().read_unaligned();
        let width = blocks(u32::from(item.add(8).cast::<u16>().read_unaligned()), format, 0);
        let height = blocks(u32::from(item.add(0xA).cast::<u16>().read_unaligned()), format, 0);
        let (pitch, shift) = readback_pitch(bits(format), width, format);
        item.add(0x58).cast::<u32>().write_unaligned(pitch);
        let depth = if item.add(0xE).read() == 3 { u32::from(item.add(0xC).cast::<u16>().read_unaligned()) } else { 1 };
        item.add(0x24).cast::<u32>().write_unaligned(depth.wrapping_mul(height).wrapping_mul(pitch >> shift));
        item.add(0x50).cast::<u64>().write_unaligned(0);
        // The getter's block: the texture's descriptor (its first 14
        // bytes), the memory flags' low two bits, the item's mip (eight
        // bytes), the bind flags, the kind. The title leaves byte 15 and
        // the last three as its stack held them; here they are 0.
        let mut block = [0u64; 4];
        let b = block.as_mut_ptr().cast::<u8>();
        b.cast::<u64>().write_unaligned(texture.add(0x38).cast::<u64>().read_unaligned());
        b.add(6).cast::<u64>().write_unaligned(texture.add(0x3E).cast::<u64>().read_unaligned());
        b.add(0xE).write(texture.add(0x10).read() & 3);
        b.add(0x10).cast::<u64>().write_unaligned(item.add(0x40).cast::<u64>().read_unaligned());
        b.add(0x18).cast::<u32>().write_unaligned(u32::from(texture.add(0xE).cast::<u16>().read_unaligned()));
        b.add(0x1C).write(item.add(0x48).read());
        set_getter(item, getter(b));
        let mut memory = texture.add(0x18).cast::<u64>().read_unaligned();
        if memory == 0 {
            // The resource's GPU address (its vtable's +88).
            let resource = texture.add(0x20).cast::<*mut usize>().read_unaligned();
            let vtable = resource.read() as *const usize;
            let gpu_address: extern "system" fn(*mut usize) -> u64 = std::mem::transmute(vtable.add(11).read());
            memory = gpu_address(resource);
        }
        let bytes = u32::from(texture.add(0xC).cast::<u16>().read_unaligned() & 0xFFF)
            .wrapping_mul(texture.add(8).cast::<u32>().read_unaligned());
        if copy_wanted(texture.add(0x30).cast::<usize>().read_unaligned(), texture.add(0x44).read()) != 0 {
            memory = new16(u64::from(bytes));
            item.add(0x50).cast::<u64>().write_unaligned(memory);
        }
        item.add(0x18).cast::<u64>().write_unaligned(memory);
        let size = if bytes != 0 { bytes } else { plain_size(item.add(8)) };
        item.add(0x24).cast::<u32>().write_unaligned(size);
        u64::from(size)
    }
}

/// Whether [`install`] placed every replacement.
static PLACED: AtomicBool = AtomicBool::new(false);

/// Whether the pager's replacements are all in (`crate::hooks` leaves out
/// the streamed chunks' detour of the placement then: it is replaced here).
pub fn placed() -> bool {
    PLACED.load(Ordering::Relaxed)
}

/// The replacements, by name: the entry compared and the function put in
/// its place.
fn replacements(p: &'static mudskipper_game::hooks::StreamPager, place: &'static Function, m: &'static mudskipper_game::mips::Mips) -> [(&'static str, &'static Function, usize); 12] {
    let mips = crate::pager_mips::replacements(m);
    [
        ("xmem_pager_init", &p.init, pager_init as *const () as usize),
        ("xmem_pager_alloc_resource_map", &p.alloc_map, pager_alloc_map as *const () as usize),
        ("xmem_pager_free_resource_map", &p.free_map, pager_free_map as *const () as usize),
        ("xmem_pager_span_encode", &p.span_encode, pager_span_encode as *const () as usize),
        ("xmem_readback_item_alloc_dest_q", &p.readback_dest, readback_dest as *const () as usize),
        ("xmem_pager_writeback_ranges_if_unaliased_q", place, chunks_placed as *const () as usize),
        mips[0],
        mips[1],
        mips[2],
        mips[3],
        mips[4],
        mips[5],
    ]
}

/// Writes each replacement, all or none: one that cannot be written takes
/// back those written before it (their entries as they were) and is the
/// error; one that cannot be taken back stops the run.
///
/// # Safety
/// Each target is mapped title code whose first bytes are its entry (all
/// compared), no thread runs it, and each hook has its function's signature
/// and does all its callers rely on.
unsafe fn replace_all(targets: &[(&str, usize, &[u8], usize)]) -> Result<(), String> {
    for (i, &(name, target, entry, hook)) in targets.iter().enumerate() {
        // SAFETY: by the contract.
        if let Err(e) = unsafe { mudskipper_loader::replace(target, entry, hook) } {
            for &(back, target, entry, _) in targets[..i].iter().rev() {
                // SAFETY: by the contract; the jump written there is exactly
                // `entry.len()` bytes of ours.
                let written = unsafe { std::slice::from_raw_parts(target as *const u8, entry.len()) }.to_vec();
                // SAFETY: as above; no thread runs it yet.
                if let Err(e) = unsafe { mudskipper_loader::patch(target, &written, entry) } {
                    panic!("pager (MUD_PAGER): {back} at {target:#x} could not be taken back after {name} failed: {e}; the pager would be half replaced");
                }
            }
            return Err(format!("{name} at {target:#x} not replaced: {e}"));
        }
    }
    Ok(())
}

/// Replaces the streaming pager's entry points and the mip functions that
/// name its memory in the image at `base` (`size` bytes) of the build
/// `hash` with the layer's allocator (`MUD_PAGER`, on by default), as the module says:
/// all of them, or none with one line.
///
/// # Safety
/// The image is mapped at `base`, `size` long, its imports are bound and
/// none of its code has run.
pub unsafe fn install(hash: &str, base: usize, size: usize) {
    let off = |why: &str| {
        println!("pager: off, {why}; the title's pager as always (MUD_PAGER)");
        tracing::warn!("pager (MUD_PAGER): off, nothing placed: {why}; the title's pager as always");
    };
    let hooks = mudskipper_game::hooks::hooks(hash);
    let (Some(p), Some(chunks), Some(m)) =
        (hooks.and_then(|h| h.stream_pager.as_ref()), hooks.and_then(|h| h.streamed.as_ref()), mudskipper_game::mips::mips(hash))
    else {
        off("no table of the pager's or the mip functions for this build of the title");
        return;
    };
    let globals = [p.window_a, p.window_size, p.window_b, p.prereserved, p.prereserved_size, p.lock, p.used, p.budget, p.peak];
    if globals.iter().any(|&rva| rva + 8 > size) || p.starved >= size {
        off("the pager's globals lie outside the image");
        return;
    }
    let all = replacements(p, &chunks.place, m);
    let names: Vec<(&str, &Function)> = all.iter().map(|&(n, f, _)| (n, f)).collect();
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &names) } {
        off(&why);
        return;
    }
    let _ = PAGER_GLOBALS.set(PagerGlobals {
        window_a: base + p.window_a,
        window_size: base + p.window_size,
        window_b: base + p.window_b,
        prereserved: base + p.prereserved,
        prereserved_size: base + p.prereserved_size,
        readback: p.readback_calls,
        base,
    });
    crate::pager_mips::set(m, base);
    pager::install(
        pager::Title {
            lock: base + p.lock,
            lock_fn: base + p.lock_fn,
            unlock_fn: base + p.unlock_fn,
            used: base + p.used,
            budget: base + p.budget,
            starved: base + p.starved,
            peak: base + p.peak,
        },
        mudskipper_hle::modules::dstorage::destination_in_flight,
    );
    let targets: Vec<(&str, usize, &[u8], usize)> = all.iter().map(|&(n, f, hook)| (n, base + f.rva, f.entry, hook)).collect();
    // SAFETY: the table is for this exact image (its hash, and every entry
    // compared above), mapped at `base`, and no title code runs yet; each
    // hook has its function's signature.
    if let Err(why) = unsafe { replace_all(&targets) } {
        off(&format!("{why}; those before it taken back"));
        return;
    }
    pager::set_live();
    PLACED.store(true, Ordering::Relaxed);
    println!(
        "pager: on, the streaming pager's and the mip functions' {} entry points replaced by the layer's allocator (MUD_PAGER)",
        targets.len()
    );
    tracing::info!(
        functions = targets.len(),
        "pager (MUD_PAGER): the streaming pager's entry points and the mip functions replaced by the layer's allocator"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

    #[test]
    fn the_table_has_all_twelve_for_the_known_build() {
        let h = mudskipper_game::hooks::hooks(KNOWN).unwrap();
        let (p, chunks, m) = (h.stream_pager.as_ref().unwrap(), h.streamed.as_ref().unwrap(), mudskipper_game::mips::mips(KNOWN).unwrap());
        let all = replacements(p, &chunks.place, m);
        let mut rvas: Vec<usize> = all.iter().map(|(_, f, _)| f.rva).collect();
        rvas.sort_unstable();
        rvas.dedup();
        assert_eq!(rvas.len(), 12, "twelve different functions");
        // Twelve different replacements. Only where the optimizer cannot
        // see that nothing in this test binary sets the replacements'
        // globals (`set` and the install are never called here): with
        // link-time optimization each then reduces to the same "not set"
        // panic and the linker folds identical bodies into one address. In
        // the game's binary the install sets them, so they stay apart.
        if cfg!(debug_assertions) {
            let mut hooks: Vec<usize> = all.iter().map(|&(_, _, h)| h).collect();
            hooks.sort_unstable();
            hooks.dedup();
            let named: Vec<(&str, usize)> = all.iter().map(|&(n, _, h)| (n, h)).collect();
            assert_eq!(hooks.len(), 12, "twelve different replacements: {named:x?}");
        }
        let mut names: Vec<&str> = all.iter().map(|&(n, _, _)| n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 12, "twelve different names");
        // A replacement's jump fits in each entry (`mudskipper_loader::replace`).
        assert!(all.iter().all(|(_, f, _)| f.entry.len() >= 5), "entries of five bytes or more");
    }

    /// Scratch code the replacements are tried on: `n` functions of
    /// `0x40` bytes, executable.
    fn scratch(n: usize) -> &'static mut [u8] {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        // SAFETY: a fresh allocation, never freed (the test's process ends).
        unsafe {
            let at = VirtualAlloc(std::ptr::null(), n * 0x40, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            assert!(!at.is_null());
            let code = std::slice::from_raw_parts_mut(at.cast::<u8>(), n * 0x40);
            code.fill(0xC3);
            code
        }
    }

    extern "system" fn nothing() {}

    #[test]
    fn all_are_replaced_or_none_is() {
        let code = scratch(3);
        let entry: &[u8] = &[0x48, 0x89, 0x5C, 0x24, 0x08, 0x57];
        for i in 0..3 {
            code[i * 0x40..i * 0x40 + entry.len()].copy_from_slice(entry);
        }
        let before = code.to_vec();
        let at = code.as_ptr() as usize;
        let hook = nothing as *const () as usize;
        // The third's entry is not what is there: the first two go back.
        let wrong: &[u8] = &[0x48, 0x89, 0x5C, 0x24, 0x08, 0x56];
        // SAFETY: scratch code no thread runs.
        let r = unsafe { replace_all(&[("a", at, entry, hook), ("b", at + 0x40, entry, hook), ("c", at + 0x80, wrong, hook)]) };
        assert!(r.is_err());
        assert!(code == before.as_slice(), "every entry as it was");
        // SAFETY: as above.
        unsafe { replace_all(&[("a", at, entry, hook), ("b", at + 0x40, entry, hook)]) }.unwrap();
        assert_eq!(code[0], 0xE9);
        assert_eq!(code[0x40], 0xE9);
        assert!(code[0x80..0x80 + entry.len()] == *entry, "the third untouched");
    }

    #[test]
    fn the_readback_pitch_is_on_256_bytes_and_compressed_rows_are_rows_of_blocks() {
        // RGBA8 (0x1C, 32 bits) 100 wide: 400 bytes, on 256: 512.
        assert_eq!(readback_pitch(32, 100, 0x1C), (512, 0));
        // At least 256.
        assert_eq!(readback_pitch(32, 1, 0x1C), (256, 0));
        // BC1 (0x47, 4 bits a texel) 256 wide: a row of blocks is four rows
        // of texels, 256 x 4 x 4 bits = 512 bytes.
        assert!(block_compressed(0x47) && block_compressed(0x62) && block_compressed(0x7C));
        assert!(!block_compressed(0x1C) && !block_compressed(0x55) && !block_compressed(0x7D));
        assert_eq!(readback_pitch(4, 256, 0x47), (512, 2));
    }
}
