//! A pass of the picture is only made anew where what it is made from is there.
//!
//! When the picture's size changes, the title calls a list of functions that make their passes anew.
//! One of them (`+0x577d3c0`) reads its target and its effect without a look at whether they are there.
//! Early in the game, or with a setting that leaves them out, they are not, and it ends the game with a
//! read near address 0. It is now left out until both are there.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::site::{self, Site};

/// The function's beginning: five registers pushed, `sub rsp, 80h`.
const PASS: Site =
    Site { at: 0x577_D3C0, bytes: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x80, 0x00, 0x00, 0x00] };
/// The instructions a jump to ours is put over: four pushes.
const MOVED: usize = 5;
/// `mov rax, [the target]; ret`, which it calls.
const TARGET: Site = Site { at: 0x577_D590, bytes: &[0x48, 0x8B, 0x05, 0x79, 0xA0, 0x41, 0x02, 0xC3] };
/// `mov rsi, [the effect]`, in it.
const EFFECT: Site = Site { at: 0x577_D44D, bytes: &[0x48, 0x8B, 0x35, 0x94, 0x8B, 0xE9, 0x02] };
/// What [`place`] compares; it changes the first alone.
pub(super) const SITES: [&Site; 3] = [&PASS, &TARGET, &EFFECT];

/// Where the title keeps the address of each.
const KEPT: [usize; 2] = [0x7B9_7610, 0x861_5FE8];

static KEPT_AT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static PASS_AS_IT_WAS: AtomicUsize = AtomicUsize::new(0);

/// Whether both are there. (Before [`place`] is done nothing is known of them: the title does as it always did.)
fn both_there(kept: &[AtomicUsize; 2]) -> bool {
    kept.iter().map(|at| at.load(Ordering::Acquire)).all(|at| {
        // SAFETY: a word of the title's image, which stays mapped; read once, as its threads write it.
        at == 0 || unsafe { (at as *const usize).read_volatile() } != 0
    })
}

/// In place of the function.
extern "system" fn made_anew() {
    if !both_there(&KEPT_AT) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("a pass was not made anew: its target or its effect is not there (said once)"));
        return;
    }
    // SAFETY: the function as it was, stored before this could be called; it takes nothing and answers nothing.
    let pass = unsafe { std::mem::transmute::<usize, extern "system" fn()>(PASS_AS_IT_WAS.load(Ordering::Acquire)) };
    pass();
}

/// Compares the function and what it reads, and then puts ours before it.
///
/// # Safety
/// `base` is a mapped image that reaches past all of it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    for (at, kept) in KEPT_AT.iter().zip(KEPT) {
        at.store(base + kept, Ordering::Release);
    }
    // SAFETY: whole instructions at the beginning of the function, compared above, none of them relative; ours has
    // its signature.
    unsafe {
        cmac_loader::detour(
            base + PASS.at,
            &PASS.bytes[..MOVED],
            &[],
            made_anew as *const () as usize,
            &PASS_AS_IT_WAS,
        )
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_two_are_where_the_function_reads_them() {
        for (site, kept) in [&TARGET, &EFFECT].into_iter().zip(KEPT) {
            let far = i32::from_le_bytes(site.bytes[3..7].try_into().unwrap());
            assert_eq!((site.at + 7).wrapping_add_signed(far as isize), kept);
        }
    }

    #[test]
    fn it_is_left_out_while_one_of_the_two_is_missing() {
        let words = [[0usize, 0], [1, 0], [0, 1], [1, 1]];
        let there = words.each_ref().map(|two| both_there(&two.each_ref().map(|w| AtomicUsize::new(w as *const _ as usize))));
        assert_eq!(there, [false, false, false, true]);
        assert!(both_there(&[AtomicUsize::new(0), AtomicUsize::new(0)]), "not known yet");
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
