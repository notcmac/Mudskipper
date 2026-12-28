//! The scene does not turn brighter or darker in one step when the phone comes out or goes away (build 1.0.2.1).
//!
//! While the phone is out, a script holds one of the title's looks for the picture, which blurs what is behind it and
//! measures the light for it. The function that sets such a look and the one that takes it away both end by asking the
//! automatic exposure to jump: for three frames it forgets what it had and takes its new aim at once. That is right for
//! a cut to another place. Here it is the same street, one frame to the next.
//!
//! Around those two functions, and for the phone's look alone, the request is taken back ([`without_a_jump`]), so the
//! exposure moves as it does when the player walks out of the shade. A jump that something else had asked for stays.
//!
//! `CMAC_PHONE_LIGHT=0` leaves the jump.
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering::*};

use super::site::{self, Site};

/// The name of the phone's look, as the title hashes it.
const PHONE: u32 = 0x89FC_4A95;
/// How many frames both functions ask for.
const JUMP: u32 = 3;
/// For how many frames the exposure still jumps, and the look a script has set (its place in a list, -1 for none).
const FRAMES: usize = 0x765_9800;
const LOOK: usize = 0xAB4_BB04;

/// Sets a look by the hash of its name: up to where it puts the look's place in [`LOOK`].
const SET: Site = Site {
    at: 0x3C2_3680,
    bytes: &[
        0x48, 0x83, 0xEC, 0x28, 0x89, 0xCA, 0x48, 0x8D, 0x0D, 0x33, 0x32, 0xF2, 0x06, 0xE8, 0xAE, 0xE9, 0xA5, 0xFC, 0x89, 0x05, 0x6C, 0x84, 0xF2,
        0x06,
    ],
};
/// Takes it away.
const CLEAR: Site =
    Site { at: 0x3C3_5F40, bytes: &[0x48, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x80, 0x3F, 0xB9, 0x03, 0x00, 0x00, 0x00, 0x48, 0x89, 0x05, 0xAE, 0x5B, 0xF1, 0x06] };
/// Both end in it: it puts its argument in [`FRAMES`].
const ASK: Site = Site { at: 0x5B7_D8F0, bytes: &[0x89, 0x0D, 0x0A, 0xBF, 0xAD, 0x01, 0xC3] };
/// The whole instructions of an entry that a jump to ours goes over.
const ENTRY: [usize; 2] = [6, 10];

static TITLES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The place of the phone's look, known since it was first set.
static PHONES: AtomicI32 = AtomicI32::new(-1);

/// Runs one of the two functions and takes back the jump it asked for.
fn without_a_jump(frames: &AtomicU32, call: impl FnOnce() -> u64) -> u64 {
    let before = frames.load(Relaxed);
    let answer = call();
    let _ = frames.compare_exchange(JUMP, before, Relaxed, Relaxed);
    answer
}

fn state() -> (&'static AtomicU32, &'static AtomicI32) {
    let base = BASE.load(Acquire);
    // SAFETY: two aligned words of the mapped image, which stays; stored before the first hook is in.
    unsafe { (AtomicU32::from_ptr((base + FRAMES) as *mut u32), AtomicI32::from_ptr((base + LOOK) as *mut i32)) }
}

extern "system" fn set(name: u32) -> u64 {
    // SAFETY: stored before this can be reached; the title's own function and argument.
    let titles: extern "system" fn(u32) -> u64 = unsafe { std::mem::transmute(TITLES[0].load(Acquire)) };
    if name != PHONE {
        return titles(name);
    }
    let (frames, look) = state();
    let answer = without_a_jump(frames, || titles(name));
    if PHONES.swap(look.load(Relaxed), Relaxed) < 0 {
        tracing::info!("phone: the light of the scene moves gently as it comes out and goes away");
    }
    answer
}

extern "system" fn clear() -> u64 {
    // SAFETY: as in `set`.
    let titles: extern "system" fn() -> u64 = unsafe { std::mem::transmute(TITLES[1].load(Acquire)) };
    let (frames, look) = state();
    let now = look.load(Relaxed);
    if now >= 0 && now == PHONES.load(Relaxed) { without_a_jump(frames, || titles()) } else { titles() }
}

/// For the known build's image at `base`, before the title runs.
pub(super) fn install(hash: &str, base: usize) {
    if !cmac_core::switch::on_unless_off("CMAC_PHONE_LIGHT") {
        tracing::info!("phone: the light of the scene jumps with it, as the title has it (CMAC_PHONE_LIGHT=0)");
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("phone: left to the title: this is another build of it");
        return;
    }
    // SAFETY: the known image is mapped for good and the title's threads have not started.
    if let Err(why) = unsafe { place(base) } {
        tracing::warn!("phone: left to the title ({why})");
    }
}

/// # Safety
/// `base` is where the known build of the title is mapped, and none of its code runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: inside the image, by the contract.
    unsafe { site::compare(base, &[&SET, &CLEAR, &ASK]) }?;
    BASE.store(base, Release);
    for (k, (site, ours)) in [(&SET, set as *const () as usize), (&CLEAR, clear as *const () as usize)].into_iter().enumerate() {
        // SAFETY: whole instructions of the entry of a function of this very program, compared above; ours has its signature. (With one of the two in
        // place alone, the phone is as it was on that side.)
        unsafe { cmac_loader::detour(base + site.at, &site.bytes[..ENTRY[k]], &[], ours, &TITLES[k]) }.map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_jump_of_that_call_is_taken_back() {
        let frames = AtomicU32::new(0);
        let asks = || {
            frames.store(JUMP, Relaxed);
            7
        };
        assert_eq!((without_a_jump(&frames, asks), frames.load(Relaxed)), (7, 0));
        // One that was already under way goes on.
        frames.store(2, Relaxed);
        without_a_jump(&frames, asks);
        assert_eq!(frames.load(Relaxed), 2);
        // What the call left otherwise is not touched.
        without_a_jump(&frames, || {
            frames.store(1, Relaxed);
            0
        });
        assert_eq!(frames.load(Relaxed), 1);
    }

    #[test]
    fn the_sites_name_the_words_it_reads() {
        // `mov [rip+..], eax`, `mov [rip+..], rax` and `mov [rip+..], ecx`.
        let word = |site: &Site, at: usize, end: usize| {
            let distance = i32::from_le_bytes(site.bytes[at..at + 4].try_into().unwrap());
            (site.at + end).wrapping_add_signed(distance as isize)
        };
        assert_eq!((word(&SET, 20, 24), word(&CLEAR, 18, 22), word(&ASK, 2, 6)), (LOOK, LOOK, FRAMES));
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_code_is_as_known() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for site in [&SET, &CLEAR, &ASK] {
            assert_eq!(site::in_file(&file, site.at, site.bytes.len()), site.bytes, "{:#x}", site.at);
        }
        // Both end in a jump to the third.
        for at in [0x3C2_36AB_usize, 0x3C3_5F67] {
            let jump = site::in_file(&file, at, 5);
            let distance = i32::from_le_bytes(jump[1..5].try_into().unwrap());
            assert_eq!((jump[0], (at + 5).wrapping_add_signed(distance as isize)), (0xE9, ASK.at));
        }
    }
}
