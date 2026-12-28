//! A search among the things a frame draws comes to an end when the thing is not there.
//!
//! They are kept in a table of groups of 16 places, found by their number: the search begins at the
//! group the number names and goes on group by group. A group with a place that was never used is
//! the end, as the thing would have been put there. Every search of this table looks for that but
//! one (`+0x50eb750`), which always goes on. It never comes back when the thing was taken away since
//! the frame that drew it, as in a teleport, a loading or a long frame; the next frame waits for it,
//! and the game ends itself half a minute later.
//!
//! The one jump with which it goes on to the next group comes by here now. If the group just looked
//! at has a place that was never used, the search leaves by its own way out.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::site::{self, Site};

/// The look at a group: its number in eax, brought into the table's size (r10d), the group's marks
/// at `[rdx + number * 144]` compared with the one looked for, and the jump to [`NEXT`] if none is it.
#[rustfmt::skip]
const LOOK: Site = Site {
    at: 0x50E_B80F,
    bytes: &[
        0x44, 0x21, 0xD0, 0x48, 0x8D, 0x1C, 0xC0, 0x48, 0xC1, 0xE3, 0x04, 0xC5, 0xF9, 0x74, 0x0C, 0x1A, 0xC5, 0x79, 0xD7, 0xD9,
        0x45, 0x85, 0xDB, 0x0F, 0x84, 0xA5, 0x01, 0x00, 0x00,
    ],
};
/// `inc eax; jmp` to [`LOOK`].
const NEXT: Site = Site { at: 0x50E_B9D1, bytes: &[0xFF, 0xC0, 0xE9, 0x37, 0xFE, 0xFF, 0xFF] };
/// Where the jump is in it.
const JUMP: usize = 2;
const JUMP_BYTES: [u8; 5] = [0xE9, 0x37, 0xFE, 0xFF, 0xFF];
/// The search's way out: the stack and the registers given back, `ret`.
#[rustfmt::skip]
const LEAVE: Site = Site {
    at: 0x50E_B910,
    bytes: &[0x48, 0x83, 0xC4, 0x28, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3],
};
/// What [`place`] compares; it changes the jump alone.
pub(super) const SITES: [&Site; 3] = [&LOOK, &NEXT, &LEAVE];

static LOOK_AT: AtomicUsize = AtomicUsize::new(0);
static LEAVE_AT: AtomicUsize = AtomicUsize::new(0);
static ENDED: AtomicU64 = AtomicU64::new(0);

/// In place of the jump. eax is one more than the group just looked at, rdx the groups. A mark of 80h
/// is a place never used, the one mark that `vpabsb` leaves negative. The look makes rbx, r11, xmm1
/// and the flags anew, and the way out has no use for them. The search has kept room for the
/// functions it calls on an aligned stack, which is what [`ended`] is called on.
#[unsafe(naked)]
unsafe extern "system" fn next_group() {
    core::arch::naked_asm!(
        "lea ebx, [rax - 1]",
        "lea rbx, [rbx + rbx*8]",
        "shl rbx, 4",
        "vpabsb xmm1, xmmword ptr [rdx + rbx]",
        "vpmovmskb r11d, xmm1",
        "test r11d, r11d",
        "jnz 2f",
        "jmp qword ptr [rip + {look}]",
        "2:",
        "call {ended}",
        "jmp qword ptr [rip + {leave}]",
        look = sym LOOK_AT,
        leave = sym LEAVE_AT,
        ended = sym ended,
    )
}

extern "system" fn ended() {
    let ended = ENDED.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(ended) {
        tracing::info!("endless search: {ended} searches for a thing no longer drawn were ended so far (said at 1, 2, 4, 8, ...)");
    }
}

/// Compares the search, and then puts ours in place of its one jump.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    LOOK_AT.store(base + LOOK.at, Ordering::Relaxed);
    LEAVE_AT.store(base + LEAVE.at, Ordering::Relaxed);
    // SAFETY: a direct jump, compared above; ours goes on where it went or leaves as the search does,
    // with all that either has use for as it was.
    unsafe { cmac_loader::jmp_site(base + NEXT.at + JUMP, &JUMP_BYTES, next_group as *const () as usize) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_jump_goes_back_to_the_look() {
        assert_eq!(NEXT.bytes[JUMP..], JUMP_BYTES);
        assert_eq!(site::goes_to(&NEXT, JUMP), LOOK.at);
        // The look's own jump, where no mark is the one looked for, goes to `inc eax`.
        let far = i32::from_le_bytes(LOOK.bytes[25..29].try_into().unwrap());
        assert_eq!((LOOK.at + 29).wrapping_add_signed(far as isize), NEXT.at);
    }

    const FREE: u8 = 0x80;
    const GONE: u8 = 0xFE;
    const WANTED: u8 = 0x12;
    const OTHER: u8 = 0x34;

    #[repr(C, align(16))]
    struct Groups([[u8; 144]; 4]);

    #[repr(C)]
    struct Looked {
        found: u32,
        mark: u32,
    }

    type Search = extern "system" fn(*const Groups, u32, u32, *mut Looked);

    /// The look and the way out of the title's search, with a beginning of our own and an end that
    /// notes that the mark was met.
    fn search(image: &Image) -> Search {
        const BEGIN: usize = 0x50E_B000;
        let found = LOOK.at + LOOK.bytes.len();
        let jump = |from: usize, to: usize| {
            let mut jump = vec![0xE9];
            jump.extend((to as i32 - (from + 5) as i32).to_le_bytes());
            jump
        };
        #[rustfmt::skip]
        let mut begin = vec![
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, // push r15, r14, r13, r12, rsi, rdi, rbp, rbx
            0x48, 0x83, 0xEC, 0x28, // sub rsp, 28h
            0x4C, 0x89, 0xCF, // mov rdi, r9
            0x89, 0xD0, // mov eax, edx
            0x45, 0x89, 0xC2, // mov r10d, r8d
            0x48, 0x89, 0xCA, // mov rdx, rcx
            0xC4, 0xE2, 0x79, 0x78, 0x47, 0x04, // vpbroadcastb xmm0, [rdi+4]
        ];
        begin.extend(jump(BEGIN + begin.len(), LOOK.at));
        image.write(BEGIN, &begin);
        let mut met = vec![0xC7, 0x07, 0x01, 0x00, 0x00, 0x00]; // mov dword [rdi], 1
        met.extend(jump(found + met.len(), LEAVE.at));
        image.write(found, &met);
        // SAFETY: the code just written, for this signature.
        unsafe { std::mem::transmute::<usize, Search>(image.base + BEGIN) }
    }

    #[test]
    fn a_search_ends_at_a_place_never_used_and_finds_what_is_there() {
        let image = Image::new(&SITES);
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        let search = search(&image);
        let mut groups = Groups([[0; 144]; 4]);
        for group in &mut groups.0 {
            group[..16].fill(OTHER);
        }
        let ask = |groups: &Groups, first: u32| {
            let mut looked = Looked { found: 0, mark: WANTED.into() };
            let before = ENDED.load(Ordering::Relaxed);
            search(groups, first, 3, &mut looked);
            (looked.found, ENDED.load(Ordering::Relaxed) - before)
        };
        // Met in the first group, and in the last after full ones and one with a thing taken away.
        groups.0[3][5] = WANTED;
        groups.0[2][0] = GONE;
        assert_eq!(ask(&groups, 3), (1, 0));
        assert_eq!(ask(&groups, 0), (1, 0));
        // From behind the end of the table back to its beginning.
        groups.0[3][5] = OTHER;
        groups.0[1][15] = WANTED;
        assert_eq!(ask(&groups, 2), (1, 0));
        // Not there: a place never used ends it, in the group itself or in one after it.
        groups.0[1][15] = FREE;
        assert_eq!(ask(&groups, 1), (0, 1));
        assert_eq!(ask(&groups, 2), (0, 1));
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
