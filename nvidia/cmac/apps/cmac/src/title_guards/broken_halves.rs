//! What hung on an object that broke goes over by bones that are there.
//!
//! When an object breaks in two, the title moves what hung on it to the other half: it asks the first
//! half for the name of the bone each thing hung on, and the other half for a bone of that name. The
//! number of the bone was noted before the break. A half that has lost its bones since, or has fewer,
//! is read past its end or at address 0. Such a bone now has no name, and a half without bones has none
//! of that name: the thing is left out, as one whose bone the other half does not have.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::site::{self, Site};

/// The question to the first half: `mov edx, [the number]; mov rcx, rax; lea r8, [..]; call; mov ecx,
/// [rax+1Ch]`.
#[rustfmt::skip]
const FIRST: Site = Site {
    at: 0x131_A8EB,
    bytes: &[
        0x8B, 0x54, 0x24, 0x74, 0x48, 0x89, 0xC1, 0x4C, 0x8D, 0x84, 0x24, 0xA0, 0x00, 0x00, 0x00, 0xE8, 0x91, 0x67, 0xA8, 0x03,
        0x8B, 0x48, 0x1C,
    ],
};
const FIRST_CALL: usize = 15;
const FIRST_BYTES: [u8; 5] = [0xE8, 0x91, 0x67, 0xA8, 0x03];
/// The question to the other: `mov r8d, [the name]; mov rcx, rax; lea rdx, [..]; call; cmp byte [..], 0`.
#[rustfmt::skip]
const OTHER: Site = Site {
    at: 0x131_A930,
    bytes: &[
        0x44, 0x8B, 0x44, 0x24, 0x78, 0x48, 0x89, 0xC1, 0x48, 0x8D, 0x94, 0x24, 0xA0, 0x00, 0x00, 0x00, 0xE8, 0xFB, 0x3E, 0xD5,
        0xFE, 0x80, 0xBC, 0x24, 0xA0, 0x00, 0x00, 0x00, 0x00,
    ],
};
const OTHER_CALL: usize = 16;
const OTHER_BYTES: [u8; 5] = [0xE8, 0xFB, 0x3E, 0xD5, 0xFE];
/// What the first calls, `(bones, number, out) -> the bone`: it goes through the pieces the bones are
/// in, by how many each has (`+6Ch`), and never looks whether there is another piece.
#[rustfmt::skip]
const BONE: Site = Site {
    at: 0x4DA_1090,
    bytes: &[
        0x41, 0xC7, 0x00, 0x00, 0x00, 0x00, 0x00, 0x45, 0x31, 0xC9, 0x4C, 0x8B, 0x59, 0x18, 0x41, 0x0F, 0xB7, 0x43, 0x6C, 0x39,
        0xD0, 0x7F, 0x1B, 0x41, 0xBA, 0x04, 0x00, 0x00, 0x00, 0x4E, 0x8B, 0x1C, 0xD1, 0x41, 0x01, 0xC1, 0x29, 0xC2, 0x49, 0xFF,
        0xC2, 0x41, 0x0F, 0xB7, 0x43, 0x6C, 0x39, 0xC2, 0x7D, 0xEB, 0x49, 0x8B, 0x4B, 0x28,
    ],
};
/// What the other calls, `(bones, out, name)`: whether there is one goes to `out`, its number to `out + 4`.
#[rustfmt::skip]
const NAMED: Site = Site {
    at: 0x6_E840,
    bytes: &[
        0x56, 0x48, 0x83, 0xEC, 0x30, 0x44, 0x89, 0xC0, 0x48, 0x89, 0xD6, 0x4C, 0x8D, 0x44, 0x24, 0x2C, 0x89, 0xC2,
    ],
};
/// What [`place`] compares; it changes the two calls alone.
pub(super) const SITES: [&Site; 4] = [&FIRST, &OTHER, &BONE, &NAMED];

/// In an object's bones: how many pieces they are in, the pieces, and how many bones there are; in a
/// piece: its bones, and how many.
const PIECES: usize = 0x14;
const PIECE: usize = 0x18;
const BONES: usize = 0x1D4;
const MOST_PIECES: u32 = 48;
const PIECE_BONES: usize = 0x28;
const PIECE_COUNT: usize = 0x6C;

/// A bone without a name. (A bone is 80 bytes long, and its name is at `+1Ch`.)
#[repr(C, align(16))]
struct Bone([u8; 80]);
static NAMELESS: Bone = Bone([0; 80]);

static BONE_AT: AtomicUsize = AtomicUsize::new(0);
static NAMED_AT: AtomicUsize = AtomicUsize::new(0);
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// Whether these bones have one of this number.
///
/// # Safety
/// `bones` is null or bones of the title's, with as many pieces as they say.
unsafe fn has(bones: *const u8, number: i32) -> bool {
    if bones.is_null() {
        return false;
    }
    // SAFETY: by the contract.
    unsafe {
        let pieces = bones.add(PIECES).cast::<u32>().read();
        let count = bones.add(BONES).cast::<i32>().read();
        if pieces > MOST_PIECES || !(0..count).contains(&number) {
            return false;
        }
        let mut left = number as u32;
        for n in 0..pieces as usize {
            let piece = bones.add(PIECE + n * 8).cast::<*const u8>().read();
            if piece.is_null() {
                return false;
            }
            let here = u32::from(piece.add(PIECE_COUNT).cast::<u16>().read());
            if left < here {
                return !piece.add(PIECE_BONES).cast::<*const u8>().read().is_null();
            }
            left -= here;
        }
    }
    false
}

fn left_out() {
    let left_out = LEFT_OUT.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(left_out) {
        tracing::info!("broken halves: {left_out} things hung on a bone that is gone, left out so far (said at 1, 2, 4, 8, ...)");
    }
}

/// In place of the question to the first half.
///
/// # Safety
/// Only the title calls it, as the function it stands for.
unsafe extern "system" fn bone(bones: *const u8, number: i32, out: *mut u32) -> *const u8 {
    // SAFETY: by the contract; the function was stored before this could be called.
    unsafe {
        if has(bones, number) {
            let ask = std::mem::transmute::<usize, unsafe extern "system" fn(*const u8, i32, *mut u32) -> *const u8>(
                BONE_AT.load(Ordering::Relaxed),
            );
            return ask(bones, number, out);
        }
        out.write(0);
    }
    left_out();
    NAMELESS.0.as_ptr()
}

/// In place of the question to the other half.
///
/// # Safety
/// As [`bone`].
unsafe extern "system" fn named(bones: *const u8, out: *mut u8, name: u32) {
    // SAFETY: by the contract; the function was stored before this could be called.
    unsafe {
        if !bones.is_null() {
            let ask = std::mem::transmute::<usize, unsafe extern "system" fn(*const u8, *mut u8, u32)>(
                NAMED_AT.load(Ordering::Relaxed),
            );
            return ask(bones, out, name);
        }
        out.write(0);
        out.add(4).write(0);
    }
    left_out();
}

/// Compares both questions and what they call, and then puts ours in both.
///
/// # Safety
/// `base` is a mapped image that reaches past all of it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    BONE_AT.store(base + BONE.at, Ordering::Relaxed);
    NAMED_AT.store(base + NAMED.at, Ordering::Relaxed);
    // SAFETY: two direct calls, compared above; ours take and answer the same. Each is good without the other.
    unsafe {
        cmac_loader::call_site(base + FIRST.at + FIRST_CALL, &FIRST_BYTES, bone as *const () as usize)
            .map_err(|e| e.to_string())?;
        cmac_loader::call_site(base + OTHER.at + OTHER_CALL, &OTHER_BYTES, named as *const () as usize)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_calls_are_the_two_questions() {
        assert_eq!(FIRST.bytes[FIRST_CALL..FIRST_CALL + 5], FIRST_BYTES);
        assert_eq!(OTHER.bytes[OTHER_CALL..OTHER_CALL + 5], OTHER_BYTES);
        assert_eq!(site::goes_to(&FIRST, FIRST_CALL), BONE.at);
        assert_eq!(site::goes_to(&OTHER, OTHER_CALL), NAMED.at);
    }

    #[test]
    fn a_bone_is_there_only_in_a_piece_that_has_it() {
        let piece = |count: u16, there: bool| {
            let mut piece = [0u64; 16];
            piece[PIECE_BONES / 8] = if there { 0x1000 } else { 0 };
            piece[PIECE_COUNT / 8] = u64::from(count) << (8 * (PIECE_COUNT % 8));
            piece
        };
        let (first, second, empty) = (piece(3, true), piece(2, true), piece(4, false));
        let mut bones = [0u64; 64];
        let set = |bones: &mut [u64; 64], pieces: &[&[u64; 16]], count: u32| {
            bones[PIECES / 8] = (pieces.len() as u64) << 32;
            for (n, piece) in pieces.iter().enumerate() {
                bones[PIECE / 8 + n] = piece.as_ptr() as u64;
            }
            bones[BONES / 8] = u64::from(count) << 32;
        };
        // SAFETY: bones of the test's own, laid out as the title's.
        let has = |bones: &[u64; 64], number: i32| unsafe { has(bones.as_ptr().cast(), number) };
        set(&mut bones, &[&first, &second], 5);
        assert_eq!([-1, 0, 2, 3, 4, 5].map(|n| has(&bones, n)), [false, true, true, true, true, false]);
        // More bones said than its pieces have; a piece that has lost its bones; none left.
        set(&mut bones, &[&first, &second], 9);
        assert!(!has(&bones, 5));
        set(&mut bones, &[&first, &empty], 7);
        assert_eq!([2, 3].map(|n| has(&bones, n)), [true, false]);
        bones[PIECE / 8] = 0;
        assert!(!has(&bones, 0));
        set(&mut bones, &[], 7);
        assert!(!has(&bones, 0));
        // SAFETY: no bones at all.
        assert!(!unsafe { super::has(std::ptr::null(), 0) });
    }

    #[test]
    fn a_missing_bone_has_no_name_and_a_missing_half_no_bone() {
        let (mut number, mut answer) = (7u32, [9u8; 8]);
        // SAFETY: places of the test's own for the answers.
        unsafe {
            let bone = bone(std::ptr::null(), 3, &mut number);
            assert_eq!((bone.add(0x1C).cast::<u32>().read(), number), (0, 0));
            named(std::ptr::null(), answer.as_mut_ptr(), 0x1234);
        }
        assert_eq!((answer[0], answer[4]), (0, 0));
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
