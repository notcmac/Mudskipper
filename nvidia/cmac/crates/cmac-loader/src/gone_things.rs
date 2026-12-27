//! Places where the game's own code (build 1.0.2.1) uses a thing that is not there, or stops
//! itself over something it can live without, and how it goes on from there.
//!
//! Most are a question whose answer is tested everywhere but in one place, or a thing that another
//! thread takes away between the question and the use. The console's threads keep other times than a
//! PC's, and its freed memory keeps what it held, so there it goes well.
//!
//! None of the game's code is changed for this. When such a place faults, the crash handler looks it
//! up in [`PLACES`]. If the code around it is the code this table was read from, and the register and
//! the address are the ones of that very fault, the thread goes on with the answer the game itself
//! has for "there is none": registers change, nothing else. Every other fault stays the crash it is.
//! A place that comes back over and over without the game getting on is left to crash too.
//!
//! `CMAC_GONE_THINGS=0` leaves all of them as they are.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_BREAKPOINT, GetLastError, SetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, EXCEPTION_RECORD};

use crate::crash::diagnostic_read;

/// The registers a place can hold nothing in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reg {
    A,
    C,
    D,
    R8,
}

impl Reg {
    fn of(self, ctx: &mut CONTEXT) -> &mut u64 {
        match self {
            Reg::A => &mut ctx.Rax,
            Reg::C => &mut ctx.Rcx,
            Reg::D => &mut ctx.Rdx,
            Reg::R8 => &mut ctx.R8,
        }
    }
}

/// What goes wrong at a place.
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// This register is 0, and what lies so many bytes behind it is read.
    Reads(Reg, usize),
    /// This register is 0, and something far behind it is read.
    ReadsFar(Reg),
    /// The second function of an object is called (`call [rax+8]`), and `rax` is no table of the game's.
    Calls,
    /// The game stops itself (`int3`).
    Stops,
}

/// How the game goes on.
#[derive(Clone, Copy, Debug)]
enum Then {
    /// From here.
    From(usize),
    /// From here, with this as the answer in `eax`.
    With(u32, usize),
    /// From the first of the two where `eax` is 0, from the second where it is not.
    Either(usize, usize),
    /// With the same instruction again, which now reads zeros.
    Zeros,
}

/// Code of the game: where it is, how long, and its FNV-1a (64 bits). (None of the game's bytes are kept here.)
#[derive(Clone, Copy, Debug)]
struct Code(usize, usize, u64);

struct Place {
    /// The instruction that faults.
    at: usize,
    fault: Fault,
    then: Then,
    /// The code around it, and where the game goes on.
    code: &'static [Code],
    /// What had happened, for the log.
    what: &'static str,
}

/// The longest piece of code compared.
const LONGEST: usize = 64;
/// The game's image is at least this long; its tables of functions are in it.
const IMAGE: usize = 0xAC0_0000;

const NO_GROUND: &str = "what a character touches was gone while its number was not: it touches nothing";
const NO_SHAPE: &str = "a character's shape was gone while its feet were put on the ground: height 0";
const NO_PAIR: &str = "one of two fast things was gone before their collision was worked out: no collision";
const NO_HALF: &str = "one half of a broken object was gone before what hung on it moved over: left out";

const fn feet(at: usize, code: &'static [Code]) -> Place {
    Place { at, fault: Fault::Reads(Reg::A, 0x28), then: Then::Zeros, code, what: NO_SHAPE }
}

const PAIR: &[Code] = &[Code(0x51c_350a, 38, 0xa2fe_3893_e16e_58ca), Code(0x51c_3534, 17, 0x0c72_a106_9512_953b)];

static PLACES: [Place; 19] = [
    // Three tables are asked for the kind of a streamed object, and only two of the answers are looked at. 255 is the
    // number the next table has "none" for. (Seen at the end of the loading, on some PCs at every start.)
    Place {
        at: 0x56_edab,
        fault: Fault::Reads(Reg::A, 0xe),
        then: Then::With(0xff, 0x56_edae),
        code: &[Code(0x56_eda1, 23, 0x6fbc_1b16_733c_4bdc), Code(0x55a_ec90, 26, 0xb9f7_aff8_2f48_a7e7)],
        what: "a streamed object was in none of the tables that know its kind: it has none",
    },
    // Three searches in the list of what a character touches.
    Place {
        at: 0x33a_e9a0,
        fault: Fault::Reads(Reg::C, 0x8),
        then: Then::With(0, 0x33a_e9d9),
        code: &[Code(0x33a_e999, 13, 0x0b10_2c3a_6d1e_63f9), Code(0x33a_e9d3, 18, 0xe187_0399_b519_cbe2)],
        what: NO_GROUND,
    },
    Place {
        at: 0x33a_e356,
        fault: Fault::Reads(Reg::C, 0x8),
        then: Then::With(0, 0x33a_e309),
        code: &[Code(0x33a_e34f, 13, 0x0b10_2c3a_6d1e_63f9), Code(0x33a_e304, 9, 0xe4c8_61e2_cf55_d2f1)],
        what: NO_GROUND,
    },
    Place {
        at: 0x33a_db05,
        fault: Fault::Reads(Reg::A, 0x30),
        then: Then::From(0x33a_dee9),
        code: &[Code(0x33a_daf5, 22, 0xbcf2_3255_4b55_43e0), Code(0x33a_dee9, 11, 0x0949_e920_3832_50a2)],
        what: NO_GROUND,
    },
    Place {
        at: 0x4be_bb60,
        fault: Fault::Reads(Reg::A, 0x650),
        then: Then::From(0x4be_bbb1),
        code: &[Code(0x4be_bb55, 18, 0x4d38_6bf3_c7dc_3119), Code(0x4be_bbb1, 13, 0x874a_5405_1e7e_2b41)],
        what: "a search for a free character met one that has no tasks yet: it is not free",
    },
    // Six functions that read how high a character's shape stands. None of them has another use for the register.
    feet(0x202_1665, &[Code(0x202_1659, 17, 0xdfd3_8f8f_ed0c_8300)]),
    feet(0x340_a489, &[Code(0x340_a482, 12, 0x0de4_2586_d2b4_f8bc)]),
    feet(0xd_6458, &[Code(0xd_644c, 17, 0xd406_106a_73bd_30d8)]),
    feet(0xd_1823, &[Code(0xd_181c, 12, 0x0dff_a586_d2cc_99f4)]),
    feet(0xc_aa81, &[Code(0xc_aa76, 17, 0xcc0f_fa49_b339_4a33)]),
    feet(0x202_6fde, &[Code(0x202_6fd2, 17, 0xcb97_13ca_beac_2226)]),
    // Two that may have met. If they had not, their place in the list is given back as always.
    Place {
        at: 0x51c_3516,
        fault: Fault::Reads(Reg::D, 0x156),
        then: Then::Either(0x51c_3534, 0x51c_3539),
        code: PAIR,
        what: NO_PAIR,
    },
    Place {
        at: 0x51c_351f,
        fault: Fault::Reads(Reg::R8, 0x156),
        then: Then::Either(0x51c_3534, 0x51c_3539),
        code: PAIR,
        what: NO_PAIR,
    },
    // An object broke in two, and what hung on it goes over to the other half. The game goes on with the next thing.
    Place {
        at: 0x131_a8c5,
        fault: Fault::Reads(Reg::C, 0),
        then: Then::From(0x131_ab2a),
        code: &[Code(0x131_a8c2, 12, 0xaa62_1d85_6bdd_61df), Code(0x131_ab2a, 15, 0x5453_661f_fa67_a653)],
        what: NO_HALF,
    },
    Place {
        at: 0x131_a90e,
        fault: Fault::Reads(Reg::C, 0),
        then: Then::From(0x131_ab2a),
        code: &[Code(0x131_a906, 11, 0xafdc_fee3_d693_4374), Code(0x131_ab2a, 15, 0x5453_661f_fa67_a653)],
        what: NO_HALF,
    },
    Place {
        at: 0x27_efbe,
        fault: Fault::Calls,
        then: Then::From(0x27_efc1),
        code: &[Code(0x27_efb1, 16, 0x500a_6b05_a3e9_1f2e), Code(0x27_efc1, 11, 0x1f5b_4365_6c8f_5b4c)],
        what: "a job's object was destroyed before its turn: the job is left out",
    },
    // Two stops of the game's own, behind which it goes on by itself.
    Place {
        at: 0x1bb_686b,
        fault: Fault::Stops,
        then: Then::From(0x1bb_686c),
        code: &[Code(0x1bb_685e, 14, 0xbdce_55a8_7cff_f5c7), Code(0x1bb_686c, 8, 0x6997_7fa9_61b8_61cf)],
        what: "a piece of the paths for walkers was in use while they were emptied: it stays",
    },
    Place {
        at: 0x3dd_e8ad,
        fault: Fault::Stops,
        then: Then::From(0x3dd_e8ae),
        code: &[Code(0x3dd_e89c, 21, 0xc232_114e_57b0_9405)],
        what: "a script still held objects as the session ended: they go all the same",
    },
    Place {
        at: 0x50e_b81a,
        fault: Fault::ReadsFar(Reg::D),
        then: Then::From(0x50e_b910),
        code: &[Code(0x50e_b80f, 27, 0xe6b4_cc97_ae96_7ce1), Code(0x50e_b910, 17, 0xa8cb_c5f5_ec1e_4f4e)],
        what: "the table of what a frame draws was not made yet: nothing found in it",
    },
];

/// What is read where a thing is gone. (On a boundary that any read of the game's can ask for.)
#[repr(C, align(64))]
struct Nothing([u8; 64]);
static NOTHING: Nothing = Nothing([0; 64]);

/// Where the game is mapped; 0: every place is left to crash.
static GAME: AtomicUsize = AtomicUsize::new(0);
/// How often the game went on, for each place.
static TIMES: [AtomicU64; PLACES.len()] = [const { AtomicU64::new(0) }; PLACES.len()];

const fn fnv1a(bytes: &[u8]) -> u64 {
    let (mut hash, mut i) = (0xcbf2_9ce4_8422_2325_u64, 0);
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u64).wrapping_mul(0x100_0000_01b3);
        i += 1;
    }
    hash
}

impl Code {
    /// Whether the game mapped at `base` has this code there now. Nothing is allocated for it.
    fn is_there(self, base: usize) -> bool {
        let mut found = [0u8; LONGEST];
        found.get_mut(..self.1).is_some_and(|found| diagnostic_read(base + self.0, found) && fnv1a(found) == self.2)
    }
}

/// Has the game mapped at `base` go on at the places of [`PLACES`]: how many of them have their code, and how many
/// there are. `None` with `CMAC_GONE_THINGS=0`. To be called once everything else that changes the game is in place:
/// a place whose code was changed is left to crash.
pub fn go_on_without_gone_things(base: usize) -> Option<(usize, usize)> {
    if std::env::var("CMAC_GONE_THINGS").is_ok_and(|v| v.trim() == "0") {
        GAME.store(0, Relaxed);
        return None;
    }
    let there = PLACES.iter().filter(|place| place.code.iter().all(|code| code.is_there(base))).count();
    GAME.store(if there > 0 { base } else { 0 }, Relaxed);
    Some((there, PLACES.len()))
}

/// For the crash handler: whether the thread goes on. If not, nothing was changed.
pub(crate) fn recover(fault: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool {
    let base = GAME.load(Relaxed);
    if base == 0 {
        return false;
    }
    let at = (fault.ExceptionAddress as usize).wrapping_sub(base);
    let Some(n) = PLACES.iter().position(|place| place.at == at) else { return false };
    let place = &PLACES[n];
    // (The thread may ask for the last error it had before all this.)
    // SAFETY: plain questions about this thread.
    let last = unsafe { GetLastError() };
    let on = place.code.iter().all(|code| code.is_there(base)) && gets_on(n, Instant::now()) && goes_on(place, base, fault, ctx);
    if on {
        let times = TIMES[n].fetch_add(1, Relaxed) + 1;
        if times.is_power_of_two() {
            tracing::warn!("the game went on at +{at:#x}: {} ({times} times so far; CMAC_GONE_THINGS=0: a crash)", place.what);
        }
    }
    // SAFETY: as above.
    unsafe { SetLastError(last) };
    on
}

/// Has `ctx` go on as `place` says if the fault is the one it is for.
fn goes_on(place: &Place, base: usize, fault: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool {
    if !is_it(place.fault, base, fault, ctx) {
        return false;
    }
    let to = match place.then {
        Then::From(to) => to,
        Then::With(answer, to) => {
            ctx.Rax = answer.into();
            to
        }
        Then::Either(none, some) => if ctx.Rax as u32 == 0 { none } else { some },
        Then::Zeros => {
            let Fault::Reads(reg, _) = place.fault else { return false };
            *reg.of(ctx) = NOTHING.0.as_ptr() as u64;
            place.at
        }
    };
    ctx.Rip = (base + to) as u64;
    true
}

/// Whether this fault is `kind`, for the game mapped at `base`.
fn is_it(kind: Fault, base: usize, fault: &EXCEPTION_RECORD, ctx: &mut CONTEXT) -> bool {
    if fault.ExceptionFlags != 0 {
        return false;
    }
    if let Fault::Stops = kind {
        return fault.ExceptionCode == EXCEPTION_BREAKPOINT;
    }
    // The rest are reads that failed: their first word is 0, their second the address.
    if fault.ExceptionCode != EXCEPTION_ACCESS_VIOLATION
        || fault.NumberParameters != 2
        || fault.ExceptionInformation[0] != 0
        || fault.ExceptionAddress as usize != ctx.Rip as usize
    {
        return false;
    }
    let read = fault.ExceptionInformation[1];
    match kind {
        Fault::Reads(reg, behind) => *reg.of(ctx) == 0 && read == behind,
        Fault::ReadsFar(reg) => *reg.of(ctx) == 0,
        Fault::Calls => {
            let table = ctx.Rax as usize;
            // (Windows says all ones for an address that no pointer can have.)
            (read == table.wrapping_add(8) || read == usize::MAX) && table.wrapping_sub(base) >= IMAGE
        }
        Fault::Stops => false,
    }
}

/// So many times at one place within so long, on one thread: the game is not getting on. (A walk over all that is around
/// the player asks a few hundred times in a frame.)
const MOST: u32 = 4096;
const WITHIN: Duration = Duration::from_millis(100);

/// Counts a fault at place `n` on this thread: false once the game no longer gets on.
fn gets_on(n: usize, now: Instant) -> bool {
    thread_local! {
        // The place, since when, how often. (Plain data: nothing is left to do for it as a thread ends.)
        static SAME: Cell<(usize, Option<Instant>, u32)> = const { Cell::new((usize::MAX, None, 0)) };
    }
    SAME.try_with(|same| {
        let (place, since, times) = same.get();
        let (since, times) = match since {
            Some(since) if place == n && now.saturating_duration_since(since) < WITHIN => (since, times.saturating_add(1)),
            _ => (now, 1),
        };
        same.set((n, Some(since), times));
        times <= MOST
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: usize = 0x1_8000_0000;

    /// The very fault of `place`; every other register holds something.
    fn fault_at(place: &Place) -> (EXCEPTION_RECORD, CONTEXT) {
        // SAFETY: plain numbers, pointers and byte arrays.
        let (mut fault, mut ctx): (EXCEPTION_RECORD, CONTEXT) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        for reg in [Reg::A, Reg::C, Reg::D, Reg::R8] {
            *reg.of(&mut ctx) = 0x5555_0000;
        }
        ctx.Rip = (BASE + place.at) as u64;
        fault.ExceptionAddress = ctx.Rip as *mut _;
        (fault.ExceptionCode, fault.NumberParameters) = (EXCEPTION_ACCESS_VIOLATION, 2);
        match place.fault {
            Fault::Reads(reg, behind) => {
                *reg.of(&mut ctx) = 0;
                fault.ExceptionInformation[1] = behind;
            }
            Fault::ReadsFar(reg) => {
                *reg.of(&mut ctx) = 0;
                fault.ExceptionInformation[1] = 0x9_0000;
            }
            Fault::Calls => {
                ctx.Rax = 0x6666_0000;
                fault.ExceptionInformation[1] = 0x6666_0008;
            }
            Fault::Stops => (fault.ExceptionCode, fault.NumberParameters) = (EXCEPTION_BREAKPOINT, 1),
        }
        (fault, ctx)
    }

    fn numbers(ctx: &CONTEXT) -> [u64; 5] {
        [ctx.Rip, ctx.Rax, ctx.Rcx, ctx.Rdx, ctx.R8]
    }

    #[test]
    fn each_place_has_its_own_code_around_it() {
        for (n, place) in PLACES.iter().enumerate() {
            assert!(PLACES[..n].iter().all(|other| other.at != place.at), "{:#x} is there twice", place.at);
            assert!(place.code.iter().all(|code| code.1 <= LONGEST));
            // The instruction itself lies in it, and so does every place the game goes on from.
            let covered = |at: usize| place.code.iter().any(|code| (code.0..code.0 + code.1).contains(&at));
            assert!(covered(place.at), "{:#x}", place.at);
            match place.then {
                Then::From(to) | Then::With(_, to) => assert!(covered(to), "{to:#x}"),
                Then::Either(none, some) => assert!(covered(none) && covered(some)),
                Then::Zeros => assert!(matches!(place.fault, Fault::Reads(_, behind) if behind + 8 <= LONGEST)),
            }
        }
    }

    #[test]
    fn the_game_goes_on_with_its_own_answer_for_none() {
        for place in &PLACES {
            let (fault, before) = fault_at(place);
            let mut ctx = before;
            assert!(goes_on(place, BASE, &fault, &mut ctx), "{:#x}", place.at);
            let to = ctx.Rip as usize - BASE;
            match place.then {
                Then::From(from) => assert_eq!((to, ctx.Rax), (from, before.Rax)),
                Then::With(answer, from) => assert_eq!((to, ctx.Rax), (from, answer.into())),
                Then::Either(_, some) => assert_eq!((to, ctx.Rax), (some, before.Rax)),
                Then::Zeros => {
                    assert_eq!(to, place.at);
                    // SAFETY: the zeros that the register now points to.
                    assert_eq!(unsafe { *((ctx.Rax as usize + 0x28) as *const u64) }, 0);
                }
            }
        }
    }

    #[test]
    fn a_pair_that_did_not_meet_gives_its_place_back() {
        let place = PLACES.iter().find(|place| place.at == 0x51c_3516).unwrap();
        let (fault, mut ctx) = fault_at(place);
        ctx.Rax = 0xffff_ffff_0000_0000; // (`eax` alone is the answer.)
        assert!(goes_on(place, BASE, &fault, &mut ctx));
        assert_eq!(ctx.Rip as usize - BASE, 0x51c_3534);
    }

    type Change = fn(&mut EXCEPTION_RECORD, &mut CONTEXT);

    #[test]
    fn any_other_fault_there_stays_a_crash() {
        for place in &PLACES {
            let mut others: Vec<Change> = vec![|fault, _| fault.ExceptionFlags = 1, |fault, _| {
                let stop = fault.ExceptionCode == EXCEPTION_BREAKPOINT;
                fault.ExceptionCode = if stop { EXCEPTION_ACCESS_VIOLATION } else { EXCEPTION_BREAKPOINT };
            }];
            if !matches!(place.fault, Fault::Stops) {
                // A write, another instruction.
                others.push(|fault, _| fault.ExceptionInformation[0] = 1);
                others.push(|_, ctx| ctx.Rip += 1);
            }
            if matches!(place.fault, Fault::Reads(..) | Fault::Calls) {
                others.push(|fault, _| fault.ExceptionInformation[1] += 0x10);
            }
            if matches!(place.fault, Fault::Reads(..) | Fault::ReadsFar(_)) {
                // A register that holds something.
                others.push(|_, ctx| (ctx.Rax, ctx.Rcx, ctx.Rdx, ctx.R8) = (8, 8, 8, 8));
            }
            for (n, other) in others.into_iter().enumerate() {
                let (mut fault, mut ctx) = fault_at(place);
                other(&mut fault, &mut ctx);
                let before = numbers(&ctx);
                assert!(!goes_on(place, BASE, &fault, &mut ctx), "{:#x}, change {n}", place.at);
                assert_eq!(numbers(&ctx), before, "{:#x}, change {n}", place.at);
            }
        }
    }

    #[test]
    fn a_table_of_the_games_own_is_not_a_destroyed_object() {
        let place = PLACES.iter().find(|place| matches!(place.fault, Fault::Calls)).unwrap();
        let (mut fault, mut ctx) = fault_at(place);
        ctx.Rax = (BASE + 0x600_0000) as u64;
        fault.ExceptionInformation[1] = BASE + 0x600_0008;
        assert!(!goes_on(place, BASE, &fault, &mut ctx));
        (ctx.Rax, fault.ExceptionInformation[1]) = (0x1000_0170_0e05_e7a0, usize::MAX);
        assert!(goes_on(place, BASE, &fault, &mut ctx), "an address no pointer can have");
    }

    #[test]
    fn a_place_that_never_gets_on_is_left_to_crash() {
        let start = Instant::now();
        assert!((0..MOST).all(|_| gets_on(3, start)));
        assert!(!gets_on(3, start));
        assert!(gets_on(4, start), "another place");
        assert!(gets_on(3, start));
        assert!((0..MOST).all(|n| gets_on(5, start + WITHIN * n)), "now and then is no loop");
        assert!(gets_on(5, start + WITHIN * MOST));
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_games_own_program_has_this_code() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for code in PLACES.iter().flat_map(|place| place.code) {
            let found = in_file(&file, code.0, code.1);
            assert_eq!(fnv1a(found), code.2, "+{:#x}", code.0);
        }
    }

    /// The bytes that will be mapped `at`, from the program's file.
    fn in_file(file: &[u8], at: usize, len: usize) -> &[u8] {
        let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let u16_at = |at: usize| usize::from(u16::from_le_bytes(file[at..at + 2].try_into().unwrap()));
        let head = u32_at(0x3c);
        let sections = head + 24 + u16_at(head + 20);
        let from = (0..u16_at(head + 6))
            .map(|n| sections + n * 40)
            .find_map(|s| {
                let (size, mapped, stored) = (u32_at(s + 16), u32_at(s + 12), u32_at(s + 20));
                (mapped..mapped + size).contains(&at).then(|| at - mapped + stored)
            })
            .expect("a section with this place");
        &file[from..from + len]
    }

    /// Goes to the game's own lookup of a kind with nothing in `rax`, as after its last question. Its own end takes the
    /// stack back and returns.
    #[unsafe(naked)]
    extern "system" fn kind_from(_at: usize) -> u32 {
        core::arch::naked_asm!("push rsi", "push rdi", "sub rsp, 0x28", "xor eax, eax", "jmp rcx")
    }

    /// The game's own code really reads through nothing and really goes on, through the handler the game runs with.
    /// (In a process of its own, as the handler stays.)
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_games_own_code_goes_on_through_the_handler() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        };
        const CHILD: &str = "CMAC_TEST_GONE_THINGS";
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--ignored", "--test-threads=1", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&child.stdout).into_owned();
            assert!(child.status.success() && said.contains("it went on"), "{said}{}", String::from_utf8_lossy(&child.stderr));
            return;
        }
        let file = std::fs::read(path).unwrap();
        // SAFETY: addresses kept for this test alone; the pages of the codes below are made, and hold the game's code.
        let base = unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0x600_0000, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(base, 0);
            for code in PLACES[0].code {
                assert!(!VirtualAlloc((base + code.0) as *const _, code.1, MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
                std::ptr::copy_nonoverlapping(in_file(&file, code.0, code.1).as_ptr(), (base + code.0) as *mut u8, code.1);
            }
            base
        };
        crate::report_crashes();
        assert_eq!(go_on_without_gone_things(base), Some((1, PLACES.len())));
        assert_eq!([kind_from(base + 0x56_edab), kind_from(base + 0x56_edab)], [0xff, 0xff]);
        assert_eq!(TIMES[0].load(Relaxed), 2);
        println!("it went on");
    }
}
