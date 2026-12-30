//! `CMAC_LISTS_OF_RETURNS` (on unless `0`): room in the title's lists of what a frame gives back.
//!
//! What a frame no longer draws is given back two frames later: until then the title keeps its number in one of two
//! lists, one for the draws' records (whose pool `record_room.rs` makes larger) and one for its other pools. Each has
//! room for 40,000 a frame, and nothing looks whether it is full. A frame that lets go of more (the player is somewhere
//! else at once, a quarter of the city goes) writes over what lies behind: the other list, then the counts themselves.
//!
//! Both now lie in memory of ours, with room for 262,144 a frame (4 MiB in all, of which only what is written is ever
//! touched). Eight instructions say where they are and how long a frame's part is; they are changed together or not at
//! all. The two words before each part are written at the title's start and never read. Once a frame, as the title
//! empties them, the log can say that one had more in it than the title has room for.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_LISTS_OF_RETURNS";

/// What gives a draw's record back, whole: the list's count raised, the number written.
#[rustfmt::skip]
const RECORD_BACK: Site = Site {
    at: 0xB_4480,
    bytes: &[
        0xB8, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x05, 0xC4, 0xDA, 0xEB, 0x08, 0xF0, 0x0F, 0xC1, 0x05, 0xE4, 0xBC, 0xF0, 0x08,
        0x8B, 0x15, 0xD6, 0xBC, 0xF0, 0x08, 0x48, 0x69, 0xD2, 0x08, 0x71, 0x02, 0x00, 0x49, 0x01, 0xD0, 0x41, 0x89, 0x4C, 0x80,
        0x08, 0xC3,
    ],
};
/// The same for the other pools, `(which pool, number)`, whole.
#[rustfmt::skip]
const OTHER_BACK: Site = Site {
    at: 0xB_44B0,
    bytes: &[
        0xB8, 0x01, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x0D, 0x74, 0xF8, 0xE6, 0x08, 0x0F, 0xB6, 0xC9, 0xC1, 0xE2, 0x08, 0xF0, 0x0F,
        0xC1, 0x05, 0xAA, 0xBC, 0xF0, 0x08, 0x09, 0xCA, 0x44, 0x8B, 0x05, 0x9D, 0xBC, 0xF0, 0x08, 0x4D, 0x69, 0xC0, 0x08, 0x71,
        0x02, 0x00, 0x4D, 0x01, 0xC1, 0x41, 0x89, 0x54, 0x81, 0x08, 0xC3,
    ],
};
/// The beginning of what empties them, once a frame: the registers kept, then the other pools' count and which frame.
#[rustfmt::skip]
const EMPTIES: Site = Site {
    at: 0x524_4D50,
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x05, 0x10, 0xB4, 0xD7, 0x03,
        0x8B, 0x0D, 0x06, 0xB4, 0xD7, 0x03,
    ],
};
/// Its first whole instructions, enough for a jump.
const EMPTIES_BEGIN: usize = 6;
/// In it: `lea rdi, [the other pools' list]; ..; imul rax, rax, a part` and `lea rsi, [the records' list]; ..; imul`.
const OTHER_LIST: Site = Site { at: 0x524_4DC6, bytes: &[0x48, 0x8D, 0x3D, 0x63, 0xEF, 0xCD, 0x03] };
const OTHER_PART: Site = Site { at: 0x524_4DE6, bytes: &[0x48, 0x69, 0xC0, 0x08, 0x71, 0x02, 0x00] };
const RECORD_LIST: Site = Site { at: 0x524_4EA3, bytes: &[0x48, 0x8D, 0x35, 0xA6, 0xD0, 0xD2, 0x03] };
const RECORD_PART: Site = Site { at: 0x524_4EBD, bytes: &[0x48, 0x69, 0xC0, 0x08, 0x71, 0x02, 0x00] };
/// What [`place`] compares, which holds all it changes.
pub(super) const SITES: [&Site; 7] =
    [&RECORD_BACK, &OTHER_BACK, &EMPTIES, &OTHER_LIST, &OTHER_PART, &RECORD_LIST, &RECORD_PART];

/// How many numbers a frame's part has room for: the title's, and ours.
const TITLES: usize = 40_000;
const ROOM: usize = 1 << 18;

/// The bytes of a frame's part: two words, and a number of four bytes each.
const fn part(room: usize) -> usize {
    8 + 4 * room
}
/// A list of ours: a part for each of two frames.
const LIST: usize = 2 * part(ROOM);

/// Where the title has its lists, and their counts for the frame at hand: the other pools', then the records'.
const LISTS: [usize; 2] = [0x8F2_3D30, 0x8F7_1F50];
const COUNTS: [usize; 2] = [0x8FC_0174, 0x8FC_0178];

/// What the last four of an instruction's seven bytes say.
#[derive(Clone, Copy)]
enum Says {
    /// Where this list is, from the instruction's end.
    Where(usize),
    /// How long a frame's part is.
    HowLong,
}

/// An instruction that is changed: the site, where it is in that, and what it says.
const CHANGES: [(&Site, usize, Says); 8] = [
    (&RECORD_BACK, 5, Says::Where(1)),
    (&RECORD_BACK, 26, Says::HowLong),
    (&OTHER_BACK, 5, Says::Where(0)),
    (&OTHER_BACK, 35, Says::HowLong),
    (&OTHER_LIST, 0, Says::Where(0)),
    (&OTHER_PART, 0, Says::HowLong),
    (&RECORD_LIST, 0, Says::Where(1)),
    (&RECORD_PART, 0, Says::HowLong),
];
const LONG: usize = 7;

static BASE: AtomicUsize = AtomicUsize::new(0);
static EMPTY: AtomicUsize = AtomicUsize::new(0);
static FULLER: AtomicU64 = AtomicU64::new(0);

/// One of [`CHANGES`] for the title at `base`: where, what stands there, and what will, with a frame's part for `room` and
/// the lists at `lists`; none where one is out of an instruction's reach.
fn change((site, at, says): (&Site, usize, Says), base: usize, lists: [usize; 2], room: usize) -> Option<(usize, [u8; LONG], [u8; LONG])> {
    let place = base + site.at + at;
    let old: [u8; LONG] = site.bytes[at..at + LONG].try_into().ok()?;
    let number = match says {
        Says::Where(list) => i32::try_from(lists[list] as i64 - (place + LONG) as i64).ok()?,
        Says::HowLong => i32::try_from(part(room)).ok()?,
    };
    let mut new = old;
    new[LONG - 4..].copy_from_slice(&number.to_le_bytes());
    Some((place, old, new))
}

/// In place of what empties them: a look at the counts first.
extern "system" fn empties() -> usize {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: two words of the title's image, which it only changes whole.
    let [others, records] = COUNTS.map(|at| unsafe { AtomicU32::from_ptr((base + at) as *mut u32) }.load(Ordering::Relaxed));
    if others.max(records) as usize > TITLES {
        let fuller = FULLER.fetch_add(1, Ordering::Relaxed) + 1;
        if site::to_say(fuller) {
            tracing::info!(
                "lists of returns: a frame gave back {records} draw records and {others} others, and the title has room for {TITLES} each; \
                 {fuller} such frames so far (said at 1, 2, 4, 8, ...)"
            );
        }
    }
    // SAFETY: the function as it was, stored before this could be called; it takes nothing.
    let title = unsafe { std::mem::transmute::<usize, extern "system" fn() -> usize>(EMPTY.load(Ordering::Acquire)) };
    title()
}

/// Compares all of it, and then has the lists in memory of ours.
///
/// # Safety
/// `base` is a mapped image that reaches past them, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    let ours = cmac_loader::near_data(base + LISTS[0], 2 * LIST).map_err(|e| e.to_string())?;
    let changes: Option<Vec<_>> = CHANGES.iter().map(|&of| change(of, base, [ours, ours + LIST], ROOM)).collect();
    let changes = changes.ok_or("our memory is out of reach")?;
    for (n, (at, old, new)) in changes.iter().enumerate() {
        // SAFETY: a whole instruction, compared above; the new one is the same with another number.
        if let Err(e) = unsafe { cmac_loader::patch(*at, old, new) } {
            // (With half of them a number would go to one place and be looked for in another.)
            for (at, old, new) in &changes[..n] {
                // SAFETY: as above, back to what it was.
                let _ = unsafe { cmac_loader::patch(*at, new, old) };
            }
            return Err(e.to_string());
        }
    }
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: a function's first whole instructions, compared above, which nothing jumps to; ours takes and answers the same.
    unsafe { cmac_loader::detour(base + EMPTIES.at, &EMPTIES.bytes[..EMPTIES_BEGIN], &[], empties as *const () as usize, &EMPTY) }
        .map_err(|e| format!("there is room, but the log will not say when it was needed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// Which frame the title is at.
    const FRAME: usize = 0x8FC_0170;

    #[test]
    fn the_eight_say_where_the_titles_lists_are_and_how_long() {
        for of in CHANGES {
            let (_, old, same) = change(of, 0, LISTS, TITLES).unwrap();
            assert_eq!(old, same, "+{:#x}", of.0.at + of.1);
        }
        assert_eq!(LISTS[0] + 2 * part(TITLES) + 0x10, LISTS[1], "the first one's old counts lie between");
        assert!(LISTS[1] + 2 * part(TITLES) + 0x10 == FRAME, "and what is at hand behind the second");
        assert!(change(CHANGES[0], 0, [1 << 40; 2], ROOM).is_none(), "out of reach");
    }

    /// As many of each as a frame gives back, then what empties them: what is in the lists, and what the title's function
    /// was asked for.
    #[test]
    fn a_frame_that_gives_back_more_than_forty_thousand_writes_over_nothing() {
        let image = Image::new(&SITES);
        image.write(LISTS[0], &vec![0xEE; FRAME - LISTS[0]]);
        image.write(FRAME, &[0; 16]);
        // Behind the beginning: add rsp, 20h; pop rbx, rbp, rdi, rsi, r12, r14, r15; ret (the answer is the first count)
        image.write(
            EMPTIES.at + EMPTIES.bytes.len(),
            &[0x48, 0x83, 0xC4, 0x20, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5E, 0x41, 0x5F, 0xC3],
        );
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        // SAFETY: the title's two functions whole and the beginning of the third, for these signatures.
        let (record, other, empty) = unsafe {
            (
                std::mem::transmute::<usize, extern "system" fn(u32)>(image.base + RECORD_BACK.at),
                std::mem::transmute::<usize, extern "system" fn(u32, u32)>(image.base + OTHER_BACK.at),
                std::mem::transmute::<usize, extern "system" fn() -> usize>(image.base + EMPTIES.at),
            )
        };
        // Where the four instructions of the emptying look, by what they say now.
        let word = |at: usize| i32::from_le_bytes(image.read(at, 4).try_into().unwrap());
        let list = |site: &Site| (image.base + site.at + LONG).wrapping_add_signed(word(site.at + 3) as isize);
        let (others, records) = (list(&OTHER_LIST), list(&RECORD_LIST));
        assert_eq!(records - others, LIST);
        assert_eq!([&OTHER_PART, &RECORD_PART].map(|site| word(site.at + 3) as usize), [part(ROOM); 2]);
        // SAFETY: inside a list of ours, by the loops below.
        let kept = |list: usize, frame: usize, n: usize| unsafe { *((list + frame * part(ROOM) + 8 + 4 * n) as *const u32) };

        for (frame, many) in [(0usize, 40_000u32), (1, 100_000)] {
            image.write(FRAME, &(frame as u32).to_le_bytes());
            image.write(COUNTS[0], &[0; 8]);
            for n in 0..many {
                record(n);
                other(n % 24, n);
            }
            assert_eq!(empty(), many as usize, "the title's own goes on");
            for n in [0, 1, many / 2, many - 1] {
                assert_eq!((kept(records, frame, n as usize), kept(others, frame, n as usize)), (n, n << 8 | n % 24));
            }
        }
        assert_eq!(FULLER.load(Ordering::Relaxed), 1, "the frame with more than the title has room for");
        assert!(image.read(LISTS[0], FRAME - LISTS[0]).iter().all(|&b| b == 0xEE), "the title's own memory");
        assert_eq!((kept(records, 0, 39_999), kept(others, 0, 0)), (39_999, 0), "the frame before");
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
