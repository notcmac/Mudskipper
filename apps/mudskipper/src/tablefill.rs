//! Whole-table fills and the global tables' lock (`MUD_TABLE_FILL=1`, read
//! once; off by default). Ported from larp (cnf-amd 2026.12.05-amd-4.2,
//! `apps/larp/src/hooks.rs` `global_table_bound` and `table_filled`,
//! GPL-3.0-or-later). Title-side detours only: the same on every card.
//!
//! **The fills** (with renderer port 2, `MUD_PORT_DESCRIPTORS=1`): the
//! title fills a transient descriptor table whole in one call of one of two
//! functions (`descriptor_table_fill`, `cctx_descriptor_table_fill_impl`:
//! the binding block, the layout, the table), whose six record stores port
//! 2 patches to mark each slot (`mudskipper_loader::descriptor_sites`).
//! Here each function is detoured instead and, after the title's own fill
//! returns, the table's slots are marked at once
//! (`mudskipper_hle::port_descriptors::mark_table`, from its layout's
//! extent). With both detours placed the stores are left as they are
//! ([`fills_placed`], `crate::run`); otherwise the stores are patched as
//! without the switch.
//!
//! **The lock**: `desc_global_table_bind_gfx_q` and
//! `desc_global_table_bind_compute_q` rewrite a global block's shared table
//! the first time in a frame (a byte per block says it is written), with no
//! lock: two threads that find the byte clear both rewrite it, and a
//! rewrite writes the render slot's entry as the null view before the fresh
//! one, so a thread recording from the table meanwhile could read a null
//! descriptor (larp saw it as a draw that read null for one frame). With
//! the detours one thread at a time is inside while the byte is clear.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use mudskipper_game::hooks::Function;

/// Whether the switch is on (`MUD_TABLE_FILL=1`).
pub(crate) fn wanted() -> bool {
    mudskipper_hle::port_descriptors::table_fill()
}

/// The two fill functions as they were (graphics, async compute), and
/// whether both detours are in.
static TABLE_FILLS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static FILLS_PLACED: AtomicBool = AtomicBool::new(false);

/// Whether both fills mark whole tables: port 2's record stores are then
/// left as they are.
pub(crate) fn fills_placed() -> bool {
    FILLS_PLACED.load(Ordering::Acquire)
}

/// In place of a descriptor table fill `fn(binding block, layout, table)`:
/// the title's fill, then the table's slots are marked.
fn table_filled<const N: usize>(block: u64, layout: u64, table: u64) -> u64 {
    // SAFETY: the function as it was, three integer arguments; it returns
    // nothing, and `rax` is passed back as it comes.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(TABLE_FILLS[N].load(Ordering::Acquire)) };
    let result = original(block, layout, table);
    // SAFETY: the layout the title's fill has just read.
    let slots = unsafe { mudskipper_hle::port_descriptors::table_slots(layout) };
    mudskipper_hle::port_descriptors::mark_table(table, slots);
    result
}

extern "system" fn table_filled_gfx(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<0>(block, layout, table)
}

extern "system" fn table_filled_compute(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<1>(block, layout, table)
}

/// The two global-table binds as they were; where the title's byte per
/// block is and how many blocks there are; the lock; first binds that took
/// it, and those that found another thread inside.
static GLOBAL_TABLE_BINDS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_WRITTEN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static GLOBAL_TABLE_COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
thread_local! {
    /// This thread is inside a bind that holds the lock (a block's setter
    /// may bind another block).
    static GLOBAL_TABLE_INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// In place of `desc_global_table_bind_*_q(context, block)`: the function,
/// with one thread at a time in it while the block's byte says its table is
/// not written this frame. A bind that finds the byte set takes no lock
/// (the byte is set after the last entry is written).
fn global_table_bound<const N: usize>(context: u64, block: u64) -> u64 {
    // SAFETY: the function as it was, two integer arguments.
    let original: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute(GLOBAL_TABLE_BINDS[N].load(Ordering::Acquire)) };
    let index = block as u32 as usize;
    let written = index < GLOBAL_TABLE_WRITTEN[1].load(Ordering::Relaxed)
        // SAFETY: the title's array of a byte per block, in its image.
        && unsafe { ((GLOBAL_TABLE_WRITTEN[0].load(Ordering::Relaxed) + index) as *const u8).read_volatile() } & 1 != 0;
    if written || GLOBAL_TABLE_INSIDE.get() {
        return original(context, block);
    }
    let held = match GLOBAL_TABLE_LOCK.try_lock() {
        Ok(held) => held,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let waited = GLOBAL_TABLE_COUNTS[1].fetch_add(1, Ordering::Relaxed) + 1;
            if waited.is_power_of_two() {
                tracing::info!(
                    "global tables (MUD_TABLE_FILL): a frame's first bind found another thread in one {waited} times so \
                     far, of {} first binds",
                    GLOBAL_TABLE_COUNTS[0].load(Ordering::Relaxed) + 1
                );
            }
            GLOBAL_TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
        }
    };
    GLOBAL_TABLE_COUNTS[0].fetch_add(1, Ordering::Relaxed);
    GLOBAL_TABLE_INSIDE.set(true);
    let result = original(context, block);
    GLOBAL_TABLE_INSIDE.set(false);
    drop(held);
    result
}

extern "system" fn global_table_bound_gfx(context: u64, block: u64) -> u64 {
    global_table_bound::<0>(context, block)
}

extern "system" fn global_table_bound_compute(context: u64, block: u64) -> u64 {
    global_table_bound::<1>(context, block)
}

/// Places the detours in the image at `base` (`size` bytes) of the build
/// `hash`: the global tables' lock, and with renderer port 2 the two fills
/// (both or neither). Each with one line.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let found = mudskipper_game::hooks::hooks(hash);
    // The lock.
    match found.and_then(|h| h.global_tables) {
        None => println!("global tables' lock: off, no hooks for this build of the title (MUD_TABLE_FILL)"),
        Some(tables) => {
            let binds: [(&str, &Function, usize); 2] = [
                ("desc_global_table_bind_gfx_q", &tables.binds[0], global_table_bound_gfx as *const () as usize),
                ("desc_global_table_bind_compute_q", &tables.binds[1], global_table_bound_compute as *const () as usize),
            ];
            let names: Vec<(&str, &Function)> = binds.iter().map(|(n, f, _)| (*n, *f)).collect();
            // SAFETY: the image is mapped at `base`, by the contract.
            match unsafe { crate::hooks::all_match(base, size, &names) } {
                Err(why) => println!("global tables' lock: off, {why} (MUD_TABLE_FILL)"),
                Ok(()) => {
                    GLOBAL_TABLE_WRITTEN[0].store(base + tables.written, Ordering::Relaxed);
                    GLOBAL_TABLE_WRITTEN[1].store(tables.blocks, Ordering::Relaxed);
                    let mut placed = 0;
                    for ((name, f, hook), original) in binds.into_iter().zip(&GLOBAL_TABLE_BINDS) {
                        // SAFETY: the table is for this exact image (its hash
                        // and the entries compared above), mapped at `base`,
                        // and no title code runs yet; the hook has the
                        // function's signature.
                        match unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
                            Ok(()) => placed += 1,
                            Err(e) => println!("global tables' lock: {name} at title+{:#x} not placed: {e} (MUD_TABLE_FILL)", f.rva),
                        }
                    }
                    println!("global tables' lock: on, {placed} of 2 binds detoured (MUD_TABLE_FILL)");
                    tracing::info!(placed, "global tables' lock (MUD_TABLE_FILL): binds detoured");
                }
            }
        }
    }
    // The fills, for renderer port 2.
    if !mudskipper_hle::port_descriptors::on() {
        println!("whole-table fills: off, renderer port 2 is off (MUD_TABLE_FILL needs MUD_PORT_DESCRIPTORS=1)");
        return;
    }
    let Some(tables) = found.and_then(|h| h.descriptor_tables) else {
        println!("whole-table fills: off, no hooks for this build of the title; the record stores are patched (MUD_TABLE_FILL)");
        return;
    };
    let fills: [(&str, &Function, usize); 2] = [
        ("descriptor_table_fill", &tables.fills[0], table_filled_gfx as *const () as usize),
        ("cctx_descriptor_table_fill_impl", &tables.fills[1], table_filled_compute as *const () as usize),
    ];
    let names: Vec<(&str, &Function)> = fills.iter().map(|(n, f, _)| (*n, *f)).collect();
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &names) } {
        println!("whole-table fills: off, {why}; the record stores are patched (MUD_TABLE_FILL)");
        return;
    }
    for (i, ((name, f, hook), original)) in fills.into_iter().zip(&TABLE_FILLS).enumerate() {
        // SAFETY: as for the binds above.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // (The first placed marks its tables; the stores, patched as
            // without the switch, mark them too.)
            println!(
                "whole-table fills: {name} at title+{:#x} not placed: {e}; {}the record stores are patched (MUD_TABLE_FILL)",
                f.rva,
                if i > 0 { "the other fill marks its tables, and " } else { "" }
            );
            return;
        }
    }
    FILLS_PLACED.store(true, Ordering::Release);
    println!("whole-table fills: on, both fills mark whole tables; the record stores are left as they are (MUD_TABLE_FILL)");
    tracing::info!("whole-table fills (MUD_TABLE_FILL): both fills detoured; the record stores left as they are");
}
