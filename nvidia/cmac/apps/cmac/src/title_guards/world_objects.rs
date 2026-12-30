//! `CMAC_WORLD_OBJECT_ROOM` (off unless asked for): room for more objects of the world that are there in full.
//!
//! What stands around far away in the world is a short entry only. As the player comes nearer it is made in
//! full, in a pool that the title makes once, at its start, for 1,500 of them. Nobody asks whether a place
//! is free: with none left the title stops the game (`+0x515566b`). A longer way to see and more traffic than
//! the title's own fill it sooner; why it fills is not known.
//!
//! The one question for the pool's size now gets 3,000, or the title's own number where that is larger. All
//! that hangs on the number is made from the pool's own afterwards, and it costs 2.7 MiB more. The log says
//! when more are in use than the title's own number, which would have ended the game.

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_WORLD_OBJECT_ROOM";

/// The question: `call` of the lookup of pools' sizes.
const ASKS: Site = Site { at: 0x5BB_10E0, bytes: &ASKS_BYTES };
const ASKS_BYTES: [u8; 5] = [0xE8, 0x5B, 0xDE, 0x51, 0xFF];
/// The lookup, `(table, buckets, pool, what to answer where the table has none) -> how many`. (`batch_contexts.rs`
/// has another pool's question to it.)
const LOOKUP: usize = 0x50C_EF40;
/// What [`place`] compares and changes.
pub(super) const SITES: [&Site; 1] = [&ASKS];

/// An object's handle has 17 bits for its place, of which the last two values are marks.
const ROOM: u32 = 3_000;

/// Where the title keeps the pool's address; in a pool: how many places it has, and how many are taken.
const POOL: usize = 0x98F_1478;
const PLACES: usize = 0xC;
const TAKEN: usize = 0x10;

/// How often the pool is looked at, and how many more are said anew.
const EVERY: Duration = Duration::from_secs(2);
const STEP: u32 = 250;

static BASE: AtomicUsize = AtomicUsize::new(0);
static LOOKUP_AT: AtomicUsize = AtomicUsize::new(0);

/// How many the pool is made for where the title's own number is `own`.
fn room(own: u32) -> u32 {
    if own == 0 { 0 } else { own.max(ROOM) }
}

/// Whether `taken` places are to be said, with `said` the last number that was.
fn to_say(taken: u32, own: u32, said: u32) -> bool {
    taken > own && taken >= said.saturating_add(STEP)
}

/// In place of the question.
extern "system" fn asked(table: usize, buckets: u32, pool: u32, default: u32) -> u32 {
    // SAFETY: the title's own function, stored before this could be called, with its arguments.
    let lookup = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, u32, u32, u32) -> u32>(LOOKUP_AT.load(Ordering::Relaxed))
    };
    let own = lookup(table, buckets, pool, default);
    let room = room(own);
    tracing::info!("world objects: room for {room} in full, the title's own number is {own}");
    if room > own {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| watch(BASE.load(Ordering::Relaxed) + POOL, own, room));
    }
    room
}

/// Looks at the pool from a thread of its own, and says when more places are taken than the title's own number.
fn watch(pool_at: usize, own: u32, room: u32) {
    let started = std::thread::Builder::new().name("cmac-objects".to_owned()).spawn(move || {
        let mut said = 0;
        loop {
            std::thread::sleep(EVERY);
            match taken(pool_at, room) {
                Ok(Some(taken)) if to_say(taken, own, said) => {
                    said = taken;
                    tracing::info!("world objects: {taken} of {room} places are taken; past {own}, the title's own number, the game would have ended");
                }
                Ok(_) => {}
                Err(()) => {
                    tracing::info!("world objects: how many places are taken is not known: the pool is not where it was looked for");
                    return;
                }
            }
        }
    });
    if let Err(e) = started {
        tracing::warn!("world objects: nobody looks how many places are taken, the thread did not start: {e}");
    }
}

/// How many places are taken in the pool whose address is at `pool_at`; none before the title has made it, and an error
/// where that is not a pool of `room` places. Nothing is read that is not there.
fn taken(pool_at: usize, room: u32) -> Result<Option<u32>, ()> {
    let word = |at: usize| {
        // SAFETY: four bytes that can be read, as just asked; the title keeps the pool to its end.
        (at.is_multiple_of(4) && can_read(at, 4)).then(|| unsafe { (at as *const u32).read_volatile() }).ok_or(())
    };
    if !pool_at.is_multiple_of(8) || !can_read(pool_at, 8) {
        return Err(());
    }
    // SAFETY: eight bytes that can be read, as just asked.
    let pool = unsafe { (pool_at as *const usize).read_volatile() };
    if pool == 0 {
        return Ok(None);
    }
    if word(pool.wrapping_add(PLACES))? != room {
        return Err(());
    }
    word(pool.wrapping_add(TAKEN)).map(Some)
}

/// Whether `len` bytes at `at` can be read.
fn can_read(at: usize, len: usize) -> bool {
    // SAFETY: plain numbers and pointers, filled in below.
    let mut pages: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a question about the address; nothing is read there.
    let told = unsafe { VirtualQuery(at as *const _, &mut pages, size_of::<MEMORY_BASIC_INFORMATION>()) };
    told != 0
        && pages.State == MEM_COMMIT
        && pages.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
        && at + len <= pages.BaseAddress as usize + pages.RegionSize
}

/// Compares the question, and then puts ours in its place.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    BASE.store(base, Ordering::Relaxed);
    LOOKUP_AT.store(base + LOOKUP, Ordering::Relaxed);
    // SAFETY: a direct call, compared above; ours takes and answers the same.
    unsafe { cmac_loader::call_site(base + ASKS.at, &ASKS_BYTES, asked as *const () as usize) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_question_goes_to_the_lookup_of_sizes() {
        assert_eq!(site::goes_to(&ASKS, 0), LOOKUP);
    }

    #[test]
    fn the_pool_gets_the_larger_number_and_none_stays_none() {
        assert_eq!([0, 1, 1_500, 3_000, 3_500].map(room), [0, 3_000, 3_000, 3_000, 3_500]);
        const { assert!(ROOM < 0x1_FFFE) };
    }

    #[test]
    fn the_title_asks_as_before_and_a_larger_number_of_its_own_stays() {
        extern "system" fn lookup(table: usize, buckets: u32, pool: u32, default: u32) -> u32 {
            if (table, buckets, pool, default) == (0x1_2345_6789, 16, 73, 1) { 3_500 } else { 0 }
        }
        LOOKUP_AT.store(lookup as *const () as usize, Ordering::Relaxed);
        assert_eq!(asked(0x1_2345_6789, 16, 73, 1), 3_500);
        assert_eq!(asked(0x1_2345_6789, 16, 74, 1), 0);
    }

    #[test]
    fn only_what_would_have_ended_the_game_is_said() {
        let mut said = 0;
        let mut lines = Vec::new();
        for taken in [0, 1_499, 1_500, 1_501, 1_600, 1_750, 1_751, 1_200, 1_900, 2_001] {
            if to_say(taken, 1_500, said) {
                said = taken;
                lines.push(taken);
            }
        }
        assert_eq!(lines, [1_501, 1_751, 2_001]);
    }

    #[test]
    fn the_places_taken_are_read_from_a_pool_of_that_size_only() {
        let pool = [0u32, 0, 0x730, 3_000, 1_234, 0];
        let taken = |address: usize, room: u32| taken(&raw const address as usize, room);
        assert_eq!(taken(0, 3_000), Ok(None), "not made yet");
        assert_eq!(taken(pool.as_ptr() as usize, 3_000), Ok(Some(1_234)));
        assert_eq!(taken(pool.as_ptr() as usize, 1_500), Err(()));
        // No address, one that nothing is at, and one that no pointer can have.
        for wrong in [0x10, usize::MAX - 0x1F, 0x1000_0170_0E05_E7A0] {
            assert_eq!(taken(wrong, 3_000), Err(()), "{wrong:#x}");
        }
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
