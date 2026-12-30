//! `CMAC_ENTRY_SIZE_GUARD` (off unless asked for): an entry of a pack that no table of the title's knows has
//! no size.
//!
//! The title asks three tables for what it knows of a pack's entry and looks at two of the answers only. The
//! function that answers an entry's size by its name reads the third one unchecked (`+0x28cdebd`), so a
//! damaged or changed file of the game, whose table is missing or short, ends the game with a read at 0Fh.
//! The function has its own answer for an entry without a size, 0, and gives that now.
//!
//! The question for an entry's type has the same fault. That one is answered from the crash handler
//! (`cmac_loader` `gone_things.rs`, `CMAC_GONE_THINGS`), which compares the code there: none of it changes here.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_ENTRY_SIZE_GUARD";

/// `call` (the third table's answer); `cmp byte [rax+0Fh], 0; jne +9; xor eax, eax`.
const ASKS: Site = Site {
    at: 0x28C_DEB8,
    bytes: &[0xE8, 0x63, 0xF3, 0xFF, 0xFF, 0x80, 0x78, 0x0F, 0x00, 0x75, 0x09, 0x31, 0xC0],
};
/// The call in it.
const CALL_BYTES: [u8; 5] = [0xE8, 0x63, 0xF3, 0xFF, 0xFF];
/// What it calls, `(pack, entry) -> the entry's record, or 0`.
const LOOKUP: usize = 0x28C_D220;
/// What [`place`] compares; it changes the call alone.
pub(super) const SITES: [&Site; 1] = [&ASKS];

/// The record of an entry without a size (which is what its byte 0Fh says).
static NO_SIZE: [u8; 16] = [0; 16];

static LOOKUP_AT: AtomicUsize = AtomicUsize::new(0);
static UNKNOWN: AtomicU64 = AtomicU64::new(0);

/// In place of the call.
extern "system" fn record(pack: usize, entry: u32) -> usize {
    // SAFETY: the title's own function, stored before this could be called, with its arguments.
    let lookup = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, u32) -> usize>(LOOKUP_AT.load(Ordering::Relaxed))
    };
    let found = lookup(pack, entry);
    if found != 0 {
        return found;
    }
    let unknown = UNKNOWN.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(unknown) {
        tracing::warn!(
            "entry sizes: entry {entry} of a pack is in none of the title's tables and has no size; {unknown} so far (said at 1, 2, 4, 8, ...). \
             A damaged or changed file of the game is the likely cause"
        );
    }
    NO_SIZE.as_ptr() as usize
}

/// Compares the call and what reads its answer, and then puts ours in the call.
///
/// # Safety
/// `base` is a mapped image that reaches past both, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    LOOKUP_AT.store(base + LOOKUP, Ordering::Relaxed);
    // SAFETY: a direct call, compared above; ours takes and answers the same.
    unsafe { cmac_loader::call_site(base + ASKS.at, &CALL_BYTES, record as *const () as usize) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_call_is_the_lookups_and_the_record_says_no_size_where_it_is_read() {
        assert_eq!(ASKS.bytes[..5], CALL_BYTES);
        assert_eq!(site::goes_to(&ASKS, 0), LOOKUP);
        assert_eq!(ASKS.bytes[5..9], [0x80, 0x78, 0x0F, 0x00]);
        assert_eq!(NO_SIZE[usize::from(ASKS.bytes[7])], 0);
    }

    #[test]
    fn an_entry_in_no_table_has_no_size_and_the_others_keep_theirs() {
        let image = Image::new(&SITES);
        // sub rsp, 28h
        image.write(ASKS.at - 4, &[0x48, 0x83, 0xEC, 0x28]);
        // No size: add rsp, 28h; ret
        let leave = [0x48, 0x83, 0xC4, 0x28, 0xC3];
        image.write(ASKS.at + ASKS.bytes.len(), &leave);
        // A size (behind the `jne`): movzx eax, byte [rax+0Fh]; add rsp, 28h; ret
        let sized = ASKS.at + 11 + usize::from(ASKS.bytes[10]);
        image.write(sized, &[0x0F, 0xB6, 0x40, 0x0F]);
        image.write(sized + 4, &leave);
        // The lookup, which gives the pack back as the record: mov rax, rcx; ret
        image.write(LOOKUP, &[0x48, 0x89, 0xC8, 0xC3]);
        // SAFETY: the code just written, for this signature.
        let size = unsafe {
            std::mem::transmute::<usize, extern "system" fn(usize, u32) -> u32>(image.base + ASKS.at - 4)
        };
        let of = |size_said: u8| {
            let mut record = [0xFFu8; 16];
            record[0xF] = size_said;
            size(record.as_ptr() as usize, 12)
        };
        assert_eq!((of(7), of(0)), (7, 0), "as the title has it");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        assert_eq!((of(7), of(0)), (7, 0), "as before");
        assert_eq!(UNKNOWN.load(Ordering::Relaxed), 0);
        // Before, this read address 0Fh.
        assert_eq!((size(0, 12), UNKNOWN.load(Ordering::Relaxed)), (0, 1));
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
