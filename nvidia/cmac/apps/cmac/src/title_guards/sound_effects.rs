//! `CMAC_SOUND_EFFECTS` (on unless `0`): no effect of a sound bus is used after it was freed.
//!
//! A bus of the title's has 36 places for effects (an echo, a filter). Some are put there for good; others come and
//! go, and one may be taken off and put back. The orders for that are made for 30 pictures a second: with many more, the
//! order that frees an effect can come before one that still uses it. A bus then had an effect whose memory was given
//! back, which ended the game in its sound, very rarely; or it lost the one it keeps for good, and its echo with it
//! until the next start.
//!
//! Each effect is followed: one that stays for good is taken off but not freed, and one that was freed is not put back,
//! so the bus does without it. All else goes on to the title's own three functions. They are asked as effects change,
//! not for every sound.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_SOUND_EFFECTS";

/// `(bus, place, frees)`: the effect of a place is taken off, and freed if it says so. Up to the first question to it.
#[rustfmt::skip]
const TAKES_OFF: Site = Site {
    at: 0x7_ACD0,
    bytes: &[
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0xFA, 0x23, 0x7F, 0x79, 0x48, 0x63, 0xFA, 0x48, 0x89, 0xCE, 0x48, 0x8B, 0x8C,
        0xF9, 0x08, 0x05, 0x00, 0x00, 0x48, 0x85, 0xC9, 0x74, 0x66, 0x45, 0x84, 0xC0, 0x74, 0x4A, 0x48, 0x8B, 0x01, 0xFF, 0x50,
        0x20, 0x84, 0xC0, 0x74, 0x27,
    ],
};
/// `(bus, place, effect, channels, begins)`: an effect is put there, and begun first if it is new. Up to where it reads the
/// thread's storage. (The loader has changed that read by the time the guards are put in; so in the next one.)
#[rustfmt::skip]
const PUTS: Site = Site {
    at: 0x7_BAA0,
    bytes: &[
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x83, 0xFA, 0x23, 0x7F, 0x6A, 0x4C, 0x89, 0xC6, 0x4D, 0x85, 0xC0,
        0x74, 0x62, 0x80, 0x7C, 0x24, 0x70, 0x00, 0x89, 0xD3, 0x48, 0x89, 0xCF, 0x74, 0x41,
    ],
};
/// `(bus, place, effect, channels)`: one is put there that stays.
#[rustfmt::skip]
const PUTS_FOR_GOOD: Site = Site {
    at: 0x196_B920,
    bytes: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38, 0x83, 0xB9, 0xCC, 0x07, 0x00, 0x00, 0x00, 0x75, 0x31],
};
/// More of it, up to the call of [`PUTS`], which it tells to begin it.
#[rustfmt::skip]
const BEGINS: Site = Site {
    at: 0x196_B94D,
    bytes: &[
        0x44, 0x89, 0xC8, 0x4C, 0x8D, 0x4C, 0x24, 0x30, 0xC6, 0x44, 0x24, 0x20, 0x01, 0x49, 0x89, 0x01, 0xE8, 0x3E, 0x01, 0x71,
        0xFE,
    ],
};
/// What [`place`] compares; it changes the beginnings of the first three.
pub(super) const SITES: [&Site; 4] = [&TAKES_OFF, &PUTS, &PUTS_FOR_GOOD, &BEGINS];
/// How long those beginnings are, in whole instructions.
const TAKES_OFF_BEGIN: usize = 6;
const PUTS_BEGIN: usize = 5;
const PUTS_FOR_GOOD_BEGIN: usize = 8;

/// The places of a bus, and where they are in it.
const PLACES: usize = 36;
const EFFECTS: usize = 0x508;

/// The three functions as they were.
static TITLES_TAKES_OFF: AtomicUsize = AtomicUsize::new(0);
static TITLES_PUTS: AtomicUsize = AtomicUsize::new(0);
static TITLES_PUTS_FOR_GOOD: AtomicUsize = AtomicUsize::new(0);
/// How often one that stays was kept, and one that was freed left out.
static KEPT: AtomicU64 = AtomicU64::new(0);
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// The effects that there are: those that stay for good, and those taken off a bus that may come back.
struct Alive {
    staying: BTreeSet<usize>,
    aside: BTreeSet<usize>,
}

static ALIVE: Mutex<Alive> = Mutex::new(Alive { staying: BTreeSet::new(), aside: BTreeSet::new() });

impl Alive {
    /// `effect` is taken off a bus, and the title means to free it if `frees`: whether it may.
    fn taken_off(&mut self, effect: usize, frees: bool) -> bool {
        let stays = self.staying.contains(&effect);
        if !frees && !stays {
            self.aside.insert(effect);
        }
        frees && !stays
    }

    /// `effect` is put on a bus, and is new if it `begins`: whether there is such a one.
    fn put(&mut self, effect: usize, begins: bool) -> bool {
        let aside = self.aside.remove(&effect);
        begins || aside || self.staying.contains(&effect)
    }
}

fn alive<R>(ask: impl FnOnce(&mut Alive) -> R) -> R {
    ask(&mut ALIVE.lock().unwrap_or_else(PoisonError::into_inner))
}

fn say(count: &AtomicU64, what: &str) {
    let times = count.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(times) {
        tracing::info!("sound effects: {what}; {times} times so far (said at 1, 2, 4, 8, ...)");
    }
}

extern "system" fn takes_off(bus: usize, place: i32, frees: u8) {
    let effect = match usize::try_from(place) {
        // SAFETY: a place of the title's own bus, which its function reads next.
        Ok(place) if place < PLACES => unsafe { ((bus + EFFECTS + 8 * place) as *const usize).read_volatile() },
        _ => 0,
    };
    let may = effect == 0 || alive(|all| all.taken_off(effect, frees != 0));
    if frees != 0 && !may {
        say(&KEPT, "one that stays on its bus was to be freed, and was kept");
    }
    // SAFETY: the function as it was, stored before this could be called, with its signature.
    let title = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, i32, u8)>(TITLES_TAKES_OFF.load(Ordering::Acquire))
    };
    title(bus, place, if may { frees } else { 0 });
}

extern "system" fn puts(bus: usize, place: i32, effect: usize, channels: usize, begins: u8) {
    let there = effect == 0 || alive(|all| all.put(effect, begins != 0));
    if !there {
        say(&LEFT_OUT, "one that was freed was to be put on a bus, and was left out");
    }
    // SAFETY: as in `takes_off`. (With no effect the title's function does nothing.)
    let title = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, i32, usize, usize, u8)>(TITLES_PUTS.load(Ordering::Acquire))
    };
    title(bus, place, if there { effect } else { 0 }, channels, begins);
}

extern "system" fn puts_for_good(bus: usize, place: i32, effect: usize, channels: u32) {
    if effect != 0 {
        alive(|all| all.staying.insert(effect));
    }
    // SAFETY: as in `takes_off`.
    let title = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, i32, usize, u32)>(TITLES_PUTS_FOR_GOOD.load(Ordering::Acquire))
    };
    title(bus, place, effect, channels);
}

/// Compares the three functions, and then has each come by here.
///
/// # Safety
/// `base` is a mapped image that reaches past them, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // (In this order, so that each is good without those behind it: one that stays is known before anything can free it, and
    // what is taken off before it is put back.)
    let hooks = [
        (&PUTS_FOR_GOOD, PUTS_FOR_GOOD_BEGIN, puts_for_good as *const () as usize, &TITLES_PUTS_FOR_GOOD),
        (&TAKES_OFF, TAKES_OFF_BEGIN, takes_off as *const () as usize, &TITLES_TAKES_OFF),
        (&PUTS, PUTS_BEGIN, puts as *const () as usize, &TITLES_PUTS),
    ];
    for (site, begin, ours, title) in hooks {
        // SAFETY: a function's first whole instructions, compared above, which nothing jumps to and none of which is told
        // from its own place; ours takes the same.
        unsafe { cmac_loader::detour(base + site.at, &site.bytes[..begin], &[], ours, title) }.map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn one_that_stays_is_not_freed_and_one_that_was_freed_does_not_come_back() {
        let mut all = Alive { staying: BTreeSet::new(), aside: BTreeSet::new() };
        // One that comes and goes: put there, taken off, put back, freed.
        assert!(all.put(0x10, true));
        assert!(!all.taken_off(0x10, false), "only taken off");
        assert!(all.put(0x10, false), "it may come back");
        assert!(all.taken_off(0x10, true), "freed");
        assert!(!all.put(0x10, false), "gone");
        // Its memory is another's now.
        assert!(all.put(0x10, true));
        // One that stays.
        all.staying.insert(0x20);
        assert!(!all.taken_off(0x20, true));
        assert!(all.put(0x20, false) && !all.taken_off(0x20, false) && all.put(0x20, false));
        assert!(all.aside.is_empty());
    }

    #[test]
    fn the_call_is_of_the_one_that_puts() {
        assert_eq!(site::goes_to(&BEGINS, 16), PUTS.at);
        let field = u32::from_le_bytes(TAKES_OFF.bytes[21..25].try_into().unwrap());
        assert_eq!((field as usize, TAKES_OFF.bytes[8]), (EFFECTS, PLACES as u8 - 1));
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read. The title's three functions, on a bus and
    /// with effects of the test's own, as orders in the wrong sequence reach them.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_functions_free_nothing_that_is_used() {
        /// An effect: its functions, and whether it was begun and freed.
        #[repr(C)]
        struct Effect {
            functions: *const [usize; 5],
            begun: u32,
            freed: u32,
            _none: [u32; 4],
        }
        extern "system" fn frees(effect: *mut Effect, _: u32) {
            // SAFETY: the test's own effect, here and below.
            unsafe { (*effect).freed += 1 };
        }
        extern "system" fn begins(effect: *mut Effect, _: u32, _: *const u64) {
            // SAFETY: as above.
            unsafe { (*effect).begun += 1 };
        }
        extern "system" fn ends(_: *mut Effect) {}
        extern "system" fn yes(_: *mut Effect) -> u8 {
            1
        }
        let functions = [
            frees as *const () as usize,
            begins as *const () as usize,
            ends as *const () as usize,
            0,
            yes as *const () as usize,
        ];
        let effect = || Effect { functions: &functions, begun: 0, freed: 0, _none: [0; 4] };

        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for ours in [false, true] {
            let image = Image::new(&[]);
            for (at, len) in [(TAKES_OFF.at, 0x90), (PUTS.at, 0x88), (PUTS_FOR_GOOD.at, 0x98)] {
                image.write(at, site::in_file(&file, at, len));
            }
            // The number of the thread's storage: the test program's own, which is there. What the title calls where a
            // thread is new to it: ret
            image.write(0x6E0_8B2C, &[0; 4]);
            image.write(0x55D_B994, &[0xC3]);
            if ours {
                // SAFETY: the code of the test's own image, which nothing runs now.
                unsafe { place(image.base) }.unwrap();
            }
            // SAFETY: the title's functions, for their signatures.
            let (take_off, put, put_for_good) = unsafe {
                (
                    std::mem::transmute::<usize, extern "system" fn(usize, i32, u8)>(image.base + TAKES_OFF.at),
                    std::mem::transmute::<usize, extern "system" fn(usize, i32, usize, *const u64, u8)>(image.base + PUTS.at),
                    std::mem::transmute::<usize, extern "system" fn(usize, i32, usize, u32)>(image.base + PUTS_FOR_GOOD.at),
                )
            };
            let mut bus = vec![0usize; 0x108];
            let at = bus.as_mut_ptr() as usize;
            // SAFETY: a place of the test's bus.
            let on = |place: usize| unsafe { ((at + EFFECTS + 8 * place) as *const usize).read_volatile() };
            let (mut comes, mut stays) = (effect(), effect());
            let (comes_at, stays_at) = (&raw mut comes as usize, &raw mut stays as usize);
            let channels = 2u64;
            let state = |effect: usize| {
                // SAFETY: the test's own effects.
                let effect = unsafe { (effect as *const Effect).read_volatile() };
                (effect.begun, effect.freed)
            };

            // One that comes and goes, in the right sequence: the same with and without ours.
            put(at, 3, comes_at, &channels, 1);
            assert_eq!((on(3), state(comes_at)), (comes_at, (1, 0)));
            take_off(at, 3, 0);
            assert_eq!((on(3), state(comes_at)), (0, (1, 0)));
            put(at, 3, comes_at, &channels, 0);
            assert_eq!((on(3), state(comes_at)), (comes_at, (1, 0)));
            take_off(at, 3, 1);
            assert_eq!((on(3), state(comes_at)), (0, (1, 1)));
            // Put back though it was freed.
            put(at, 3, comes_at, &channels, 0);
            assert_eq!(on(3), if ours { 0 } else { comes_at });

            // One that stays, freed by a late order, and put back.
            put_for_good(at, 5, stays_at, 2);
            assert_eq!((on(5), state(stays_at)), (stays_at, (1, 0)));
            take_off(at, 5, 1);
            assert_eq!((on(5), state(stays_at)), (0, (1, u32::from(!ours))));
            put(at, 5, stays_at, &channels, 0);
            assert_eq!(on(5), stays_at);
            // Places there are none of.
            take_off(at, 36, 1);
            put(at, 36, comes_at, &channels, 1);
            assert_eq!([&KEPT, &LEFT_OUT].map(|count| count.load(Ordering::Relaxed)), [u64::from(ours); 2]);
        }
    }
}
