//! The title's count of its streaming memory never goes below nought.
//!
//! A job of the streaming sets whole pages of 64 KiB aside before it knows what it needs, and gives back
//! what it did not use: the pages less the small pieces handed out for it. The pages were counted as the
//! console lays its blocks out, the small pieces are counted at their own size, so the small ones can come
//! to more than the pages. The title takes what is given back as a number without a sign and stops the
//! game when that is more than it has in use (`+0x221c150`), which a number below nought always is.
//!
//! What a job lacks is owed now, and paid from what is given back next. The count then ends where the
//! memory really is.
//!
//! The other thing here is a read far outside a texture's class. The function that adds a texture to a job
//! takes the end of the entry before from an entry's own end, where the entries lie one behind another, and
//! does so for the very first one too, which has none before it (`+0xfd193`).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Bytes that were lacking and are not paid yet.
static OWED: AtomicU64 = AtomicU64::new(0);

/// What a job gives back in the end: the pages it had set aside, less the small pieces handed out for it.
pub(super) fn left_of(pages: i32, small: i32) -> i64 {
    (i64::from(pages) << 16) - i64::from(small)
}

/// What the title is told of `given` bytes (below nought: so many are lacking).
pub(super) fn told(given: i64) -> u64 {
    if given < 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!("textures: small ones came to {} bytes more than a job had set aside; what is given back next pays for them (said once)", given.unsigned_abs());
        });
    }
    settle(&OWED, given)
}

/// Pays what is owed from `given`, and answers what is left of it.
fn settle(owed: &AtomicU64, given: i64) -> u64 {
    let mut before = owed.load(Relaxed);
    loop {
        // (Wide enough for both.)
        let left = i128::from(given) - i128::from(before);
        let (told, still) = if left < 0 { (0, (-left) as u64) } else { (left as u64, 0) };
        match owed.compare_exchange_weak(before, still, Relaxed, Relaxed) {
            Ok(_) => return told,
            Err(now) => before = now,
        }
    }
}

/// `cmp byte [rsp+2Eh], 0; je; lea r8d, [r14-1]; sub r9w, [r15+r8*2+18h]`: from an entry's end (r9w) the end of the one
/// before (r14 is the entry's number, r15 its class), where they lie one behind another.
#[rustfmt::skip]
const BEFORE: (usize, [u8; 17]) = (
    0xF_D188,
    [0x80, 0x7C, 0x24, 0x2E, 0x00, 0x74, 0x0A, 0x45, 0x8D, 0x46, 0xFF, 0x66, 0x47, 0x2B, 0x4C, 0x47, 0x18],
);
/// The same as a function (its own return address lies on the stack, so the byte is 8 further up), with nothing for the
/// first entry. A job only comes here with that one when it asks for the level that is there already: it has nothing to
/// give back.
#[rustfmt::skip]
const STUB: [u8; 27] = [
    0x80, 0x7C, 0x24, 0x36, 0x00, // cmp byte [rsp+36h], 0
    0x74, 0x0F, // je out
    0x45, 0x8D, 0x46, 0xFF, // lea r8d, [r14-1]
    0x45, 0x85, 0xF6, // test r14d, r14d
    0x74, 0x07, // jz first
    0x66, 0x47, 0x2B, 0x4C, 0x47, 0x18, // sub r9w, [r15+r8*2+18h]
    0xC3, // out: ret
    0x45, 0x31, 0xC9, // first: xor r9d, r9d
    0xC3, // ret
];

/// Has the first entry of a class left without one before it.
///
/// # Safety
/// The known build of the game is mapped at `base`, and none of its code runs yet.
pub(super) unsafe fn first_entry(base: usize) -> Result<(), String> {
    // SAFETY: whole instructions, compared first, which no branch enters but at the beginning; the stub does what they do.
    unsafe { cmac_loader::call_stub(base + BEFORE.0, &BEFORE.1, &STUB) }.map_err(|e| format!("the first entry of a class: {e}"))
}

#[cfg(test)]
mod tests {
    use crate::title_guards::site::{Site, image::Image};
    use super::*;

    #[test]
    fn a_job_can_lack_bytes() {
        assert_eq!(left_of(3, 0x1_1000), 0x1_F000);
        assert_eq!(left_of(1, 0x1_1000), -0x1000);
        assert_eq!(left_of(0, -0x3000), 0x3000);
        assert_eq!(left_of(0x8000, 0), 0x8000_0000, "2 GiB of pages");
    }

    #[test]
    fn what_is_lacking_is_paid_by_what_comes_next_and_the_count_ends_right() {
        let owed = AtomicU64::new(0);
        // One page set aside, and 0x11000 bytes handed out.
        let (mut count, mut really) = (0x1_0000u64, 0x1_1000i64);
        for (n, (given, still)) in [(-0x1000, 0x1000), (0x800, 0x800), (0x3000, 0), (0xD800, 0)].into_iter().enumerate() {
            let told = settle(&owed, given);
            count = count.checked_sub(told).expect("the title would stop the game");
            assert_eq!(owed.load(Relaxed), still);
            // (The first is the job's own: nothing of its memory comes back yet.)
            really -= if n == 0 { 0 } else { given };
        }
        assert_eq!((count, really), (0, 0));
        assert_eq!([-5, 0, -7, 13].map(|given| settle(&owed, given)), [0, 0, 0, 1]);
    }

    #[test]
    fn many_threads_lose_nothing() {
        let (owed, told) = (AtomicU64::new(0), AtomicU64::new(0));
        std::thread::scope(|threads| {
            for n in 0..4i64 {
                let (owed, told) = (&owed, &told);
                threads.spawn(move || {
                    for turn in 0..5000i64 {
                        let given = if (turn + n) % 2 == 0 { -300 } else { 700 };
                        told.fetch_add(settle(owed, given), Relaxed);
                    }
                });
            }
        });
        assert_eq!(told.load(Relaxed) as i64 - owed.load(Relaxed) as i64, 4 * 2500 * (700 - 300));
    }

    #[test]
    fn the_first_entry_has_none_before_it_and_the_others_what_they_had() {
        let site = Site { at: BEFORE.0, bytes: &BEFORE.1 };
        let ask = |ours: bool| {
            let image = Image::new(&[&site]);
            let begin = [
                0x41u8, 0x56, 0x41, 0x57, // push r14; push r15
                0x48, 0x83, 0xEC, 0x38, // sub rsp, 38h
                0x49, 0x89, 0xCE, 0x49, 0x89, 0xD7, // mov r14, rcx; mov r15, rdx
                0x44, 0x88, 0x4C, 0x24, 0x2E, // mov [rsp+2Eh], r9b
                0x4D, 0x89, 0xC1, // mov r9, r8
            ];
            image.write(BEFORE.0 - begin.len(), &begin);
            let end = [
                0x41, 0x0F, 0xB7, 0xC1, // movzx eax, r9w
                0x48, 0x83, 0xC4, 0x38, 0x41, 0x5F, 0x41, 0x5E, 0xC3, // add rsp, 38h; pop r15; pop r14; ret
            ];
            image.write(BEFORE.0 + BEFORE.1.len(), &end);
            if ours {
                // SAFETY: the code of the test's own image, which nothing runs now.
                unsafe { first_entry(image.base) }.unwrap();
            }
            // SAFETY: the code just written, for this signature: an entry's number, its class, its end, and whether they lie
            // one behind another.
            let range = unsafe {
                std::mem::transmute::<usize, extern "system" fn(u64, *const u16, u64, u64) -> u32>(image.base + BEFORE.0 - begin.len())
            };
            let mut class = [0u16; 16];
            class[12..15].copy_from_slice(&[5, 9, 14]);
            let others = [(1, 9, 1), (2, 14, 1), (1, 9, 0), (0, 5, 0)];
            let mut all = others.map(|(n, end, behind)| range(n, class.as_ptr(), end, behind)).to_vec();
            if ours {
                all.push(range(0, class.as_ptr(), 5, 1));
            }
            all
        };
        assert_eq!(ask(false), [4, 5, 9, 5]);
        assert_eq!(ask(true), [4, 5, 9, 5, 0]);
    }
}
