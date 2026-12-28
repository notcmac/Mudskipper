//! An entity counts as there once it is made, not before.
//!
//! The title keeps a word for each place of a pool of entities: the next free place, or a mark that
//! says that the place is taken. To make an entity (`+0xe50f40`) it takes a free place and marks it,
//! and only then has the memory for it made, builds the entity in it and stores the addresses the
//! entity is found by. A thread that clears the world at that moment walks the pool by its marks,
//! meets the half-made entity and writes through an address that is not stored yet. A teleport does
//! just that: it clears the world while people are put in it.
//!
//! The mark is now set by the last step of the making. Until then nobody else can take the place, as
//! it is no longer among the free ones.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use super::site::{self, Site};

/// `mov rcx, [the pool]`, at the making's beginning.
const WHICH: Site = Site { at: 0xE5_0F49, bytes: &[0x48, 0x8B, 0x0D, 0xC0, 0xDC, 0x1F, 0x09] };
/// The end of taking a place: the exchange, the count of those taken, the mark, and the look at the
/// pool's memory, whose test stops the game without it.
#[rustfmt::skip]
const TAKE: Site = Site {
    at: 0xE5_0F86,
    bytes: &[
        0xF0, 0x4C, 0x0F, 0xB1, 0x59, 0x20, 0x75, 0xD0, 0xF0, 0xFF, 0x41, 0x10, 0x8B, 0x41, 0x30, 0x4C, 0x8B, 0x41, 0x28, 0x43,
        0x09, 0x04, 0x88, 0x48, 0x8B, 0x39, 0x48, 0x85, 0xFF,
    ],
};
/// The mark in it: `mov eax, [rcx+30h]; mov r8, [rcx+28h]; or [r8+r9*4], eax`.
const MARK: std::ops::Range<usize> = 12..23;
/// Nothing, in as many bytes.
const NOTHING: [u8; 11] = [0x0F, 0x1F, 0x80, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x40, 0x00];
/// The making's end: the entity's number goes into edx, two more addresses are stored, and the last
/// call stores the number in the entity.
#[rustfmt::skip]
const END: Site = Site {
    at: 0xE5_1011,
    bytes: &[
        0x89, 0xC2, 0x48, 0x8B, 0x0D, 0xBE, 0x92, 0x30, 0x09, 0x48, 0x89, 0xD0, 0x48, 0xC1, 0xE0, 0x04, 0x48, 0x01, 0xC1, 0x48,
        0x89, 0x8F, 0x28, 0x0C, 0x00, 0x00, 0x48, 0x8D, 0x8F, 0x80, 0x0A, 0x00, 0x00, 0x48, 0x03, 0x05, 0xAF, 0x92, 0x30, 0x09,
        0x48, 0x89, 0x87, 0x30, 0x0C, 0x00, 0x00, 0xE8, 0xBB, 0x2E, 0x05, 0x04, 0x48, 0x89, 0xF8, 0x48, 0x83, 0xC4, 0x28, 0x5F,
        0x5E, 0xC3,
    ],
};
/// Where the call is in it.
const CALL: usize = 47;
const CALL_BYTES: [u8; 5] = [0xE8, 0xBB, 0x2E, 0x05, 0x04];
/// What it calls: `mov [rcx], rdx; ret`.
const STORE: Site = Site { at: 0x4EA_3F00, bytes: &[0x48, 0x89, 0x11, 0xC3] };
/// Where the title keeps the pool's address.
const POOL: usize = 0xA04_EC10;
/// What [`place`] compares; it changes the mark and the call.
pub(super) const SITES: [&Site; 4] = [&WHICH, &TAKE, &END, &STORE];

/// Where a pool has the address of its places' words, and the mark.
const WORDS: usize = 0x28;
const TAKEN: usize = 0x30;

static POOL_AT: AtomicUsize = AtomicUsize::new(0);

/// Marks place `number` of `pool` as taken, after all that was written before.
///
/// # Safety
/// `pool` is one of the title's, with a place of that number.
unsafe fn mark(pool: *const u8, number: usize) {
    // SAFETY: by the contract; the title changes the words with atomic instructions too.
    unsafe {
        let word = pool.add(WORDS).cast::<*mut u32>().read().add(number);
        AtomicU32::from_ptr(word).fetch_or(pool.add(TAKEN).cast::<u32>().read(), Ordering::AcqRel);
    }
}

/// In place of the last call: the number, as it was, and then the mark.
///
/// # Safety
/// Only the title calls it, at the end of making an entity, with the number's place and the number.
unsafe extern "system" fn made(at: *mut u64, number: u64) {
    // SAFETY: by the contract; the pool is there while an entity of it is made.
    unsafe {
        at.write(number);
        mark((POOL_AT.load(Ordering::Relaxed) as *const *const u8).read(), number as usize);
    }
}

/// Compares the making, has its last call mark the place, and then takes the first mark out.
///
/// # Safety
/// `base` is a mapped image that reaches past all of it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    POOL_AT.store(base + POOL, Ordering::Relaxed);
    // SAFETY: a direct call, compared above; ours does what the function it called did.
    unsafe { cmac_loader::call_site(base + END.at + CALL, &CALL_BYTES, made as *const () as usize) }
        .map_err(|e| e.to_string())?;
    // (If this fails the place is marked twice, which is as it always was.)
    // SAFETY: three whole instructions that no branch enters; eax and r8 are made anew after them.
    unsafe { cmac_loader::patch(base + TAKE.at + MARK.start, &TAKE.bytes[MARK], &NOTHING) }
        .map_err(|e| format!("the first mark stays: {e}"))
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_places_are_what_they_are_said_to_be() {
        let far = i32::from_le_bytes(WHICH.bytes[3..7].try_into().unwrap());
        assert_eq!((WHICH.at + 7).wrapping_add_signed(far as isize), POOL);
        assert_eq!(END.bytes[CALL..CALL + 5], CALL_BYTES);
        assert_eq!(site::goes_to(&END, CALL), STORE.at);
        assert_eq!(TAKE.bytes[MARK], [0x8B, 0x41, 0x30, 0x4C, 0x8B, 0x41, 0x28, 0x43, 0x09, 0x04, 0x88]);
        assert_eq!(MARK.len(), NOTHING.len());
    }

    #[test]
    fn only_the_place_itself_is_marked_and_keeps_its_word() {
        let mut words = [5u32, 6, 7, 8];
        let mut pool = [0u64; 8];
        pool[WORDS / 8] = words.as_mut_ptr() as u64;
        pool[TAKEN / 8] = 0x2_0000;
        // SAFETY: a pool of the test's own, with four places.
        unsafe { mark(pool.as_ptr().cast(), 2) };
        assert_eq!(words, [5, 6, 0x2_0007, 8]);
    }

    #[test]
    fn the_first_mark_goes_and_the_last_call_is_ours() {
        let image = Image::new(&SITES);
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        let take = image.read(TAKE.at, TAKE.bytes.len());
        assert_eq!(take[MARK], NOTHING);
        assert_eq!((&take[..MARK.start], &take[MARK.end..]), (&TAKE.bytes[..MARK.start], &TAKE.bytes[MARK.end..]));
        let end = image.read(END.at, END.bytes.len());
        assert_eq!((&end[..CALL], &end[CALL + 5..]), (&END.bytes[..CALL], &END.bytes[CALL + 5..]));
        assert!(end[CALL] == 0xE8 && end[CALL..CALL + 5] != CALL_BYTES);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
