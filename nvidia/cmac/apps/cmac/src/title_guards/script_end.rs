//! The scripts' objects are all gone before their pools are taken down.
//!
//! As a session ends, the title has the scripts' objects collected once and then takes their pools
//! down. Some objects have something to do at their end, and let go of others with it: those are only
//! collected the next time, there is none, and the pool stops the game because it still holds some
//! (`+0x3dde8ad`). The collection says whether any object had something to do, and nobody looks. It is
//! now run again until none had.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::site::{self, Site};

/// The end of a session: `mov ecx, 8` and five calls, the third of them the collection.
#[rustfmt::skip]
const END: Site = Site {
    at: 0x29D_FB5A,
    bytes: &[
        0xB9, 0x08, 0x00, 0x00, 0x00, 0xE8, 0x7C, 0x94, 0x85, 0xFF, 0xE8, 0x77, 0x62, 0xFF, 0xFF, 0xE8, 0xB2, 0x70, 0x66, 0x01,
        0xE8, 0xBD, 0x92, 0x42, 0x01, 0xE8, 0xC8, 0x70, 0x66, 0x01,
    ],
};
const CALL: usize = 15;
const CALL_BYTES: [u8; 5] = [0xE8, 0xB2, 0x70, 0x66, 0x01];
/// The collection, which goes on into the function that answers for it.
#[rustfmt::skip]
const COLLECT: Site = Site {
    at: 0x404_6C20,
    bytes: &[
        0x48, 0x83, 0xEC, 0x28, 0xB9, 0x01, 0x00, 0x00, 0x00, 0x31, 0xD2, 0xE8, 0xC0, 0xEB, 0x9B, 0xFC, 0xE8, 0xBB, 0x64, 0xC9,
        0xFC, 0x90, 0x48, 0x83, 0xC4, 0x28, 0xE9, 0x71, 0x9C, 0xD1, 0xFD,
    ],
};
/// What [`place`] compares; it changes the call alone.
pub(super) const SITES: [&Site; 2] = [&END, &COLLECT];

/// Objects that make others at their end could go on for ever.
const MOST: u32 = 64;

static COLLECT_AT: AtomicUsize = AtomicUsize::new(0);

/// Collects until nothing had anything to do, and answers how often that was.
fn until_nothing_is_left(mut collect: impl FnMut() -> bool) -> u32 {
    let mut times = 1;
    while collect() && times < MOST {
        times += 1;
    }
    times
}

/// In place of the call.
extern "system" fn collected() {
    // SAFETY: the title's own function, stored before this could be called, where the title calls it.
    let collect =
        unsafe { std::mem::transmute::<usize, extern "system" fn() -> u8>(COLLECT_AT.load(Ordering::Relaxed)) };
    let times = until_nothing_is_left(|| collect() != 0);
    tracing::info!("script end: the scripts' objects were collected {times} times as the session ended");
}

/// Compares the end of a session and the collection, and then puts ours in the call.
///
/// # Safety
/// `base` is a mapped image that reaches past both, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    COLLECT_AT.store(base + COLLECT.at, Ordering::Relaxed);
    // SAFETY: a direct call, compared above, of a function that takes nothing and whose answer is not looked at.
    unsafe { cmac_loader::call_site(base + END.at + CALL, &CALL_BYTES, collected as *const () as usize) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_call_is_the_collection() {
        assert_eq!(END.bytes[CALL..CALL + 5], CALL_BYTES);
        assert_eq!(site::goes_to(&END, CALL), COLLECT.at);
    }

    #[test]
    fn it_is_run_until_nothing_had_anything_to_do() {
        let after = |mut busy: u32| {
            until_nothing_is_left(|| {
                let was = busy > 0;
                busy = busy.saturating_sub(1);
                was
            })
        };
        assert_eq!([0, 1, 3, 63, 64, 1000].map(after), [1, 2, 4, 64, 64, 64]);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
