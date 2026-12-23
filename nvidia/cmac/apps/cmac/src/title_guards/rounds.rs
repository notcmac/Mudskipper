//! `CMAC_GROUP_ROUND_GUARD` (on unless `0`): the title's physics solves a large
//! group of bodies with helper threads, one round after another, and a helper
//! that is late for its round can be counted in the next one. That round then
//! waits for a thread that has left, for ever, and the title's 30 s watchdog
//! ends the game (`+0x22106e0`, breakpoint 0x80000003). Ours, 2026-12-23, from
//! the owner's hang dump of 2026-12-22; neither vodka v0.9.0 nor LARP More
//! Better v0.8.1 has it.
//!
//! The group's block (`r13` at the leader, `rdi` at a helper): `+0x168` flags,
//! `+0x170` the round's number, `+0x174` the phase, `+0x178` how many threads
//! were asked, `+0x17c` how many helpers signed up, `+0x180` how many take part.
//!
//! - The leader (`+0x322bc9`) clears `+0x178`, `+0x17c` and `+0x180`, counts the
//!   round up, writes the thread count at `+0x178` and queues its helpers. It
//!   gives the group on before it waits for them, so the next leader can start
//!   while a helper of the round before is still on its way in.
//! - A helper (`+0x4bae4fb`) compares the round's number with its own and only
//!   then adds itself to `+0x17c`: two steps, and the next round can start
//!   between them.
//!
//! Here the round's number stands beside the thread count (`+0x178` is only ever
//! compared with nothing), and a helper signs up by one exchange of the eight
//! bytes that hold both: it succeeds in its own round or not at all. A helper
//! turned away takes the way out the title has for a late one. Two reads after
//! that have the same gap (the round compared first, the count of threads or the
//! flags read second): their order is turned round, in place.

const BLOCK_ASKED: u8 = 0x78; // + 0x100, with the helpers signed up in the upper half

/// A place in the title's code: its address, its bytes and what stands there instead.
struct Place {
    rva: usize,
    was: &'static [u8],
    now: Now,
}

enum Now {
    /// As many bytes, in place.
    Same(&'static [u8]),
    /// A call to code of ours.
    Stub(&'static [u8]),
}

/// The leader's `mov [r13+178h], ebp`: the round's number (`[rsp+40h]`, 8 further
/// inside the call) above the count. `ecx` is the title's to clear 25 bytes on.
const ASK: Place = Place {
    rva: 0x32_2c20,
    was: &[0x41, 0x89, 0xad, BLOCK_ASKED, 0x01, 0x00, 0x00],
    now: Now::Stub(&[
        0x8b, 0x4c, 0x24, 0x48, // mov ecx,[rsp+48h]
        0xc1, 0xe1, 0x08, // shl ecx,8
        0x09, 0xe9, // or ecx,ebp
        0x41, 0x89, 0x8d, BLOCK_ASKED, 0x01, 0x00, 0x00, // mov [r13+178h],ecx
        0xc3,
    ]),
};

/// The helper's `mov eax,[rdi+170h]` / `cmp eax,r14d`, before the title's own
/// `jne` to the way out: signs up where the round is `r14d`'s. Equal: signed up,
/// and the upper half of `rax` is how many were before. `rcx` and `rdx` are free
/// there.
const JOIN: Place = Place {
    rva: 0x4ba_e4fb,
    was: &[0x8b, 0x87, 0x70, 0x01, 0x00, 0x00, 0x44, 0x39, 0xf0],
    now: Now::Stub(&[
        0x48, 0x8b, 0x87, BLOCK_ASKED, 0x01, 0x00, 0x00, // mov rax,[rdi+178h]
        0x44, 0x89, 0xf1, // again: mov ecx,r14d
        0xc1, 0xe1, 0x08, // shl ecx,8
        0x31, 0xc1, // xor ecx,eax
        0xc1, 0xe9, 0x08, // shr ecx,8
        0x75, 0x15, // jne out
        0x8d, 0x51, 0x01, // lea edx,[rcx+1]
        0x48, 0xc1, 0xe2, 0x20, // shl rdx,32
        0x48, 0x01, 0xc2, // add rdx,rax
        0xf0, 0x48, 0x0f, 0xb1, 0x97, BLOCK_ASKED, 0x01, 0x00, 0x00, // lock cmpxchg [rdi+178h],rdx
        0x75, 0xde, // jne again
        0xc3, // out: ret
    ]),
};

/// The helper's `mov ebx,1` / `lock xadd [rdi+17ch],ebx`: already counted, the
/// number is in `rax`'s upper half. (Between the two the title only keeps `rbx`.)
const COUNTED: Place = Place {
    rva: 0x4ba_e50f,
    was: &[0xbb, 0x01, 0x00, 0x00, 0x00, 0xf0, 0x0f, 0xc1, 0x9f, 0x7c, 0x01, 0x00, 0x00],
    now: Now::Same(&[
        0x48, 0x89, 0xc3, // mov rbx,rax
        0x48, 0xc1, 0xeb, 0x20, // shr rbx,32
        0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00, // nop
    ]),
};

/// The helper's round compared, then its number with the threads that take part.
const PART: Place = Place {
    rva: 0x4ba_e54d,
    was: &[
        0x8b, 0x87, 0x70, 0x01, 0x00, 0x00, // mov eax,[rdi+170h]
        0x44, 0x39, 0xf0, // cmp eax,r14d
        0x0f, 0x85, 0x9e, 0x00, 0x00, 0x00, // jne out
        0x3b, 0x9f, 0x80, 0x01, 0x00, 0x00, // cmp ebx,[rdi+180h]
        0x0f, 0x83, 0x92, 0x00, 0x00, 0x00, // jae out
    ],
    now: Now::Same(&[
        0x8b, 0x8f, 0x80, 0x01, 0x00, 0x00, // mov ecx,[rdi+180h]
        0x44, 0x3b, 0xb7, 0x70, 0x01, 0x00, 0x00, // cmp r14d,[rdi+170h]
        0x0f, 0x85, 0x9a, 0x00, 0x00, 0x00, // jne out
        0x39, 0xcb, // cmp ebx,ecx
        0x0f, 0x83, 0x92, 0x00, 0x00, 0x00, // jae out
    ]),
};

/// The helper's round compared after a phase, then the flags for the next.
const FLAGS: Place = Place {
    rva: 0x4ba_e5c4,
    was: &[
        0x8b, 0x87, 0x70, 0x01, 0x00, 0x00, // mov eax,[rdi+170h]
        0x44, 0x39, 0xf0, // cmp eax,r14d
        0x75, 0x23, // jne out
        0x8b, 0x87, 0x68, 0x01, 0x00, 0x00, // mov eax,[rdi+168h]
    ],
    now: Now::Same(&[
        0x8b, 0x87, 0x68, 0x01, 0x00, 0x00, // mov eax,[rdi+168h]
        0x44, 0x3b, 0xb7, 0x70, 0x01, 0x00, 0x00, // cmp r14d,[rdi+170h]
        0x75, 0x1f, // jne out
        0x66, 0x90, // nop
    ]),
};

/// In the order they are put in: the two halves of signing up last, for one
/// without the other counts wrong. Each of the others does no harm alone.
const PLACES: [&Place; 5] = [&ASK, &PART, &FLAGS, &COUNTED, &JOIN];

impl Place {
    /// # Safety
    /// The title's image is mapped at `base` and none of its threads runs.
    unsafe fn put(&self, base: usize) -> Result<(), cmac_loader::DetourError> {
        // SAFETY: whole instructions with no branch into them but at the first
        // (read in the build's code); the loader compares the bytes again.
        unsafe {
            match self.now {
                Now::Same(now) => cmac_loader::patch(base + self.rva, self.was, now),
                Now::Stub(stub) => cmac_loader::call_stub(base + self.rva, self.was, stub),
            }
        }
    }
}

pub(super) fn install(hash: &str, base: usize) {
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("physics rounds: no guard for this build of the title");
        return;
    }
    for place in PLACES {
        // SAFETY: the known image is mapped and the title's threads have not started.
        let code = unsafe { std::slice::from_raw_parts((base + place.rva) as *const u8, place.was.len()) };
        if code != place.was {
            tracing::warn!(rva = place.rva, "physics rounds: other code there, nothing changed");
            return;
        }
    }
    for place in PLACES {
        // SAFETY: as above.
        let Err(error) = (unsafe { place.put(base) }) else { continue };
        tracing::warn!(rva = place.rva, %error, "physics rounds: guard not put in");
        // Counted without having signed up is worse than neither.
        if place.rva == JOIN.rva
            && let Now::Same(now) = COUNTED.now
        {
            // SAFETY: as above; `COUNTED` was put in just before.
            if let Err(error) = unsafe { cmac_loader::patch(base + COUNTED.rva, now, COUNTED.was) } {
                tracing::error!(%error, "physics rounds: the title's own count is not back");
            }
        }
        return;
    }
    tracing::info!("physics rounds: a helper late for its round is not counted in the next (CMAC_GROUP_ROUND_GUARD=0 leaves the title's own)");
}

/// The places changed, and how many bytes at each.
#[cfg(test)]
pub(super) fn places() -> impl Iterator<Item = (usize, usize)> {
    PLACES.into_iter().map(|p| (p.rva, p.was.len()))
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    fn same(place: &Place) -> &'static [u8] {
        match place.now {
            Now::Same(now) | Now::Stub(now) => now,
        }
    }

    /// Where the 32-bit or 8-bit branch at `at` of the code of `place` goes.
    fn goes(place: &Place, code: &[u8], at: usize) -> usize {
        let (len, by) = if code[at] == 0x0f {
            (6, i32::from_le_bytes(code[at + 2..at + 6].try_into().unwrap()) as isize)
        } else {
            (2, code[at + 1] as i8 as isize)
        };
        (place.rva + at + len).wrapping_add_signed(by)
    }

    #[test]
    fn what_is_written_in_place_is_as_long_and_leaves_by_the_titles_own_ways() {
        for place in [&COUNTED, &PART, &FLAGS] {
            assert_eq!(same(place).len(), place.was.len(), "{:#x}", place.rva);
        }
        assert_eq!((goes(&PART, PART.was, 9), goes(&PART, PART.was, 21)), (0x4ba_e5fa, 0x4ba_e5fa));
        assert_eq!((goes(&PART, same(&PART), 13), goes(&PART, same(&PART), 21)), (0x4ba_e5fa, 0x4ba_e5fa));
        assert_eq!((goes(&FLAGS, FLAGS.was, 9), goes(&FLAGS, same(&FLAGS), 13)), (0x4ba_e5f2, 0x4ba_e5f2));
        // The title's `jne` between signing up and the count is left where it is.
        assert_eq!(JOIN.rva + JOIN.was.len(), 0x4ba_e504);
        assert_eq!(COUNTED.rva - 5, 0x4ba_e50a, "and its `mov [rsp+30h],rbx`");
        let stub = same(&JOIN);
        assert_eq!((goes(&JOIN, stub, 0x12), goes(&JOIN, stub, 0x27)), (JOIN.rva + stub.len() - 1, JOIN.rva + 7));
        assert_eq!((stub.last(), same(&ASK).last()), (Some(&0xc3), Some(&0xc3)));
    }

    /// A group's block, as far as the round's fields.
    #[repr(C, align(16))]
    struct Group {
        other: [u8; 0x170],
        round: AtomicU32,
        phase: AtomicU32,
        /// The threads asked for and, above, the helpers signed up.
        joined: AtomicU64,
        part: AtomicU32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(at: *const u8, bytes: usize, how: u32, protect: u32) -> *mut u8;
    }

    /// `code` in a page of its own, never freed.
    fn page(code: &[u8]) -> usize {
        // SAFETY: a private page, written before anything runs in it.
        unsafe {
            let p = VirtualAlloc(std::ptr::null(), 4096, 0x3000, 0x40);
            assert!(!p.is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), p, code.len());
            p as usize
        }
    }

    /// Runs a helper's way in at `code` for `group` as one of `round`: how many
    /// had signed up before it, or -1 where it was turned away.
    #[unsafe(naked)]
    unsafe extern "system" fn come_in(code: usize, group: *const Group, round: u32) -> i64 {
        std::arch::naked_asm!(
            "push rdi",
            "push rbx",
            "push r14",
            "sub rsp, 64",
            "mov rdi, rdx",
            "mov r14d, r8d",
            "mov rax, rcx",
            "call rax",
            "add rsp, 64",
            "pop r14",
            "pop rbx",
            "pop rdi",
            "ret",
        )
    }

    /// Runs the leader's stub for `group`: `count` threads asked for in `round`.
    #[unsafe(naked)]
    unsafe extern "system" fn ask(code: usize, group: *const Group, round: u32, count: u32) {
        std::arch::naked_asm!(
            "push rbp",
            "push r13",
            "sub rsp, 88",
            "mov r13, rdx",
            "mov ebp, r9d",
            "mov [rsp + 64], r8d",
            "call rcx",
            "add rsp, 88",
            "pop r13",
            "pop rbp",
            "ret",
        )
    }

    /// The helper's code from the round's check to the count, as the title has
    /// it, with its two ways out made returns: patched by `install`'s own steps.
    fn way_in() -> usize {
        let mut code = JOIN.was.to_vec();
        code.extend([0x0f, 0x85, 0x16, 0x00, 0x00, 0x00]); // jne late
        code.extend([0x48, 0x89, 0x5c, 0x24, 0x30]); // mov [rsp+30h],rbx
        code.extend(COUNTED.was);
        code.extend([0x89, 0xd8, 0xc3, 0x90]); // mov eax,ebx; ret
        code.extend([0x48, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff, 0xc3]); // late: mov rax,-1; ret
        assert_eq!(code.len(), 45);
        assert_eq!(COUNTED.rva - JOIN.rva, JOIN.was.len() + 6 + 5);
        page(&code)
    }

    #[test]
    fn a_helper_signs_up_in_its_own_round_and_in_no_other() {
        let group = Group { other: [0; 0x170], round: AtomicU32::new(7), phase: AtomicU32::new(0), joined: AtomicU64::new(0), part: AtomicU32::new(0) };
        let (asks, comes) = (page(same(&ASK)), way_in());
        // SAFETY: the pages hold the code above and `group` lives through every call.
        unsafe {
            // The title's own code, where the next round starts between the check and
            // the count, cannot be shown in one thread; its plain way first.
            assert_eq!((come_in(comes, &group, 7), come_in(comes, &group, 7), come_in(comes, &group, 6)), (0, 1, -1));
            assert_eq!(group.joined.load(Ordering::Relaxed) >> 32, 2);
            let base = comes - JOIN.rva;
            COUNTED.put(base).unwrap();
            JOIN.put(base).unwrap();
            // The round before has just been cleared: nobody is taken, whatever its number says.
            group.joined.store(0, Ordering::Relaxed);
            assert_eq!(come_in(comes, &group, 7), -1);
            assert_eq!(group.joined.load(Ordering::Relaxed), 0);
            // Round 8 asks for three threads: its own helpers are taken, late ones not.
            ask(asks, &group, 8, 3);
            assert_eq!(group.joined.load(Ordering::Relaxed), 8 << 8 | 3);
            assert_eq!((come_in(comes, &group, 7), come_in(comes, &group, 9)), (-1, -1));
            assert_eq!((come_in(comes, &group, 8), come_in(comes, &group, 8), come_in(comes, &group, 7)), (0, 1, -1));
            assert_eq!(group.joined.load(Ordering::Relaxed), 2 << 32 | 8 << 8 | 3);
            // The number's upper byte is not kept, on either side.
            group.joined.store(0, Ordering::Relaxed);
            ask(asks, &group, 0xab00_0009, 255);
            assert_eq!((come_in(comes, &group, 0xab00_0009), group.joined.load(Ordering::Relaxed)), (0, 1 << 32 | 9 << 8 | 255));
        }
    }

    /// Rounds one after another with helpers of old rounds coming in all the
    /// time: what a round has counted is what came in for it.
    #[test]
    fn rounds_count_their_own_helpers_only() {
        const ROUNDS: u32 = 20_000;
        let group = Group { other: [0; 0x170], round: AtomicU32::new(0), phase: AtomicU32::new(0), joined: AtomicU64::new(0), part: AtomicU32::new(0) };
        let (asks, comes) = (page(same(&ASK)), way_in());
        // SAFETY: as above; nothing runs there yet.
        unsafe {
            COUNTED.put(comes - JOIN.rva).unwrap();
            JOIN.put(comes - JOIN.rva).unwrap();
        }
        let taken: Vec<AtomicU32> = (0..=ROUNDS).map(|_| AtomicU32::new(0)).collect();
        let (group, taken) = (&group, &taken);
        std::thread::scope(|s| {
            let mut helpers = Vec::new();
            for late in 0..3u32 {
                helpers.push(s.spawn(move || {
                    loop {
                        let round = group.round.load(Ordering::Relaxed);
                        // SAFETY: as above.
                        if round > late && unsafe { come_in(comes, group, round - late) } >= 0 {
                            taken[(round - late) as usize].fetch_add(1, Ordering::Relaxed);
                        }
                        if round == ROUNDS {
                            return;
                        }
                    }
                }));
            }
            let mut counted = vec![0u32; ROUNDS as usize + 1];
            for round in 1..=ROUNDS {
                // (What the clear takes away is the round before's count.)
                counted[round as usize - 1] = (group.joined.swap(0, Ordering::SeqCst) >> 32) as u32;
                group.round.fetch_add(1, Ordering::SeqCst);
                // SAFETY: as above.
                unsafe { ask(asks, group, round, 4) };
                std::hint::spin_loop();
            }
            helpers.into_iter().for_each(|h| h.join().unwrap());
            counted[ROUNDS as usize] = (group.joined.load(Ordering::SeqCst) >> 32) as u32;
            for (round, (counted, taken)) in counted.iter().zip(taken).enumerate().skip(1) {
                assert_eq!(*counted, taken.load(Ordering::Relaxed), "round {round}");
            }
        });
    }
}
