//! Room for more of the records that streaming keeps, one for each texture.
//!
//! The title makes their pool once, at its start, for 40,000 of them. A long session, or a mission
//! that loads another part of the world, can use them all up, and the title stops the game at the
//! next one it needs (`+0x3e425da`). The one call that makes the pool now asks for 60,000. All that
//! hangs on the number is made from the pool's own afterwards, and it costs less than a megabyte.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::site::{self, Site};

/// The call: `mov rcx, rdi; mov edx, esi; mov r8d, 10h; mov dword [rdi+20h], 0; call`.
#[rustfmt::skip]
const MAKE: Site = Site {
    at: 0x5DC_104F,
    bytes: &[
        0x48, 0x89, 0xF9, 0x89, 0xF2, 0x41, 0xB8, 0x10, 0x00, 0x00, 0x00, 0xC7, 0x47, 0x20, 0x00, 0x00, 0x00, 0x00, 0xE8, 0x2A,
        0x4A, 0xD9, 0xFF,
    ],
};
/// Where the call is in it.
const CALL: usize = 18;
const CALL_BYTES: [u8; 5] = [0xE8, 0x2A, 0x4A, 0xD9, 0xFF];
/// What it calls, `(pool, how many, bytes of each)`: its beginning.
const MAKER: Site =
    Site { at: 0x5B5_5A90, bytes: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD7] };
/// The table the records are found by is made for the number the pool has and 4,096 more: `mov ecx,
/// 1000h; add ecx, [rax+0Ch]; add rsp, 28h`.
const TABLE: Site =
    Site { at: 0x1D4_B850, bytes: &[0xB9, 0x00, 0x10, 0x00, 0x00, 0x03, 0x48, 0x0C, 0x48, 0x83, 0xC4, 0x28] };
/// What [`place`] compares; it changes the call alone.
pub(super) const SITES: [&Site; 3] = [&MAKE, &MAKER, &TABLE];

/// A record's number has 16 bits, of which the last two values are marks: with the table's 4,096 more
/// this stays below them.
const ROOM: u32 = 60_000;

static MAKER_AT: AtomicUsize = AtomicUsize::new(0);

/// How many the pool is made for when the title asks for `asked`.
fn room(asked: u32) -> u32 {
    if asked == 0 { 0 } else { asked.max(ROOM) }
}

/// In place of the call.
extern "system" fn made(pool: usize, asked: u32, bytes: u32) -> usize {
    let room = room(asked);
    tracing::info!("texture records: room for {room}, the title asked for {asked}");
    // SAFETY: the title's own function, stored before this could be called, with its arguments.
    let make = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, u32, u32) -> usize>(MAKER_AT.load(Ordering::Relaxed))
    };
    make(pool, room, bytes)
}

/// Compares the call and what hangs on the number, and then puts ours in the call.
///
/// # Safety
/// `base` is a mapped image that reaches past all of it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    MAKER_AT.store(base + MAKER.at, Ordering::Relaxed);
    // SAFETY: a direct call, compared above; ours takes and answers the same.
    unsafe { cmac_loader::call_site(base + MAKE.at + CALL, &CALL_BYTES, made as *const () as usize) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_call_is_the_one_that_makes_the_pool() {
        assert_eq!(MAKE.bytes[CALL..], CALL_BYTES);
        assert_eq!(site::goes_to(&MAKE, CALL), MAKER.at);
    }

    #[test]
    fn every_number_stays_below_the_marks() {
        let more = u32::from_le_bytes(TABLE.bytes[1..5].try_into().unwrap());
        assert!(ROOM + more < 0xFFFE, "twice the title's 40,000 would not");
        assert_eq!([0, 1, 40_000, 60_000, 61_000].map(room), [0, 60_000, 60_000, 60_000, 61_000]);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
