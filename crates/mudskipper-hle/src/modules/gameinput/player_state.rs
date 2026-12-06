//! What the game says of its player, for the keyboard-and-mouse stand-in
//! pad's keys (`MUD_KBM_GAME=1`, `MUD_KBM_CONTEXT`): on foot, or in
//! a vehicle and the vehicle's kind.
//!
//! Nothing here is new about the game: it is what `title_cheats` already
//! knows of this build (1.0.2.1) and checks at load. The player's ped is
//! `[+0xab56e38]`, the player's current vehicle `[+0xab760c8]` (null on
//! foot), a vehicle's kind a byte at `+0xfa` (what cheats 7 and 10 compare
//! against 12-14). Before anything is read, the game's code that names
//! these three is compared with the bytes `title_cheats` compares (its
//! checks "player ped", "vehicle repair cheat" and "cheat vehicle 7"), as
//! the loader left them (`mudskipper_loader::same_code`). On another build
//! nothing is read and the stand-in keeps its on-foot keys.
//!
//! The globals are plain ones (no thread-local block): a read is three
//! `ReadProcessMemory` calls of our own process, each poll (8 ms).

use std::sync::OnceLock;

use super::PlayerState;
use crate::title_settings::peek;

/// `[+0xab56e38]`: the player's ped (`title_cheats::PLAYER_PED`).
const PLAYER_PED: usize = 0xab5_6e38;
/// `[+0xab760c8]`: the player's current vehicle
/// (`title_cheats::PLAYER_VEHICLE`).
const PLAYER_VEHICLE: usize = 0xab7_60c8;
/// A vehicle's kind, a byte in it (`title_cheats::VEHICLE_KIND`).
const VEHICLE_KIND: usize = 0xfa;

/// Code of the game's, compared before the first read: what, where, the
/// bytes (hex). The same bytes as `title_cheats::CHECKS` has for them.
struct Check {
    what: &'static str,
    at: usize,
    hex: &'static str,
}

const CHECKS: [Check; 3] = [
    // The cheats' "cheat used" mark: `mov rax, [player ped]` at +4.
    Check {
        what: "player ped",
        at: 0x301_19a0,
        hex: "4883ec28488b058d54b4074885c074264883782000741f8b05cf1d93073b05150fef047411e8060b32008b05bc1d93078905020fef044883c428c3",
    },
    // The heal cheat's vehicle part: `mov rdi, [player vehicle]` first.
    Check {
        what: "player vehicle",
        at: 0x301_1a91,
        hex: "488b3d3046b6074885ff74444889f9e81b97d0fe8b8f9c000000e8f05704024885c0742c8b88c40000004885c97421488bb8c800000048c1e102488d1c894889f9e8a9cad1004883c7144883c3ec75ee",
    },
    // Cheat vehicle 7's wrapper: `mov rax, [player vehicle]` at +0xd,
    // then `mov al, [rax + 0xfa]`, the kind it compares.
    Check {
        what: "vehicle kind",
        at: 0x301_1ce0,
        hex: "4883ec28803dbe5b8e06007518488b05d443b6074885c074118a80fa00000004f43c0373054883c428c348b96b976ce5ce91271de817000000b907000000baffffffff4883c428e934feffff",
    },
];

/// `hex` as bytes.
fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// `n` bytes of our own process at `at`, if they can be read.
fn read_bytes(at: usize, n: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = vec![0u8; n];
    let mut done = 0usize;
    // SAFETY: the kernel copies at most `n` bytes into `out`, and fails
    // where there is nothing to read.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), n, &mut done) };
    (ok != 0 && done == n).then_some(out)
}

/// Whether the game's code in the image at `base` names the globals as
/// expected (`Err`: the first check that differs).
fn verify(base: usize) -> Result<(), &'static str> {
    for c in &CHECKS {
        let expected = bytes(c.hex);
        let live = read_bytes(base + c.at, expected.len());
        if !live.is_some_and(|live| mudskipper_loader::same_code(&live, &expected)) {
            return Err(c.what);
        }
    }
    Ok(())
}

/// The player's state in the image at `base`, its code checked.
fn read_at(base: usize) -> PlayerState {
    let Some(ped) = peek(base + PLAYER_PED, 8) else {
        return PlayerState::Unknown("the player cannot be read");
    };
    if ped == 0 {
        return PlayerState::Unknown("no player in the world yet");
    }
    match peek(base + PLAYER_VEHICLE, 8) {
        None => PlayerState::Unknown("the player's vehicle cannot be read"),
        Some(0) => PlayerState::OnFoot,
        Some(vehicle) => PlayerState::InVehicle { kind: peek(vehicle as usize + VEHICLE_KIND, 1).map(|k| k as u8) },
    }
}

/// What the game says of its player now. The first call compares the
/// game's code (the title is running by then: the input module is made by
/// its code) and says in the log what it found.
pub(super) fn read() -> PlayerState {
    static VERIFIED: OnceLock<Result<(), &'static str>> = OnceLock::new();
    let Some(base) = crate::runtime::main_image() else {
        return PlayerState::Unknown("the game's image is not there yet");
    };
    let verified = VERIFIED.get_or_init(|| {
        let found = verify(base);
        match found {
            Ok(()) => tracing::info!("keyboard and mouse: the game's player globals are the ones expected; the keys follow on foot / in a vehicle"),
            Err(what) => tracing::info!(differs = what, "keyboard and mouse: the game's code is not the one expected (another build?); on-foot keys only"),
        }
        found
    });
    match verified {
        Ok(()) => read_at(base),
        Err(_) => PlayerState::Unknown("the game's code is not the one expected (another build?)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    /// The globals are where the compared instructions say (the next
    /// instruction plus the displacement in them), as `title_cheats`'
    /// test finds them; the kind is the byte the wrapper loads.
    #[test]
    fn the_checks_name_the_globals() {
        let target = |i: usize, disp_at: usize, next: usize| {
            let b = bytes(CHECKS[i].hex);
            assert_eq!(b.len() * 2, CHECKS[i].hex.len());
            let disp = i32::from_le_bytes(b[disp_at..disp_at + 4].try_into().unwrap());
            (CHECKS[i].at + next).wrapping_add_signed(disp as isize)
        };
        // mov rax, [rip+d] at +4 of the "cheat used" mark.
        assert_eq!(target(0, 7, 11), PLAYER_PED);
        // mov rdi, [rip+d] at the vehicle part's start.
        assert_eq!(target(1, 3, 7), PLAYER_VEHICLE);
        // mov rax, [rip+d] at +0xd of cheat 7's wrapper; mov al, [rax+d32]
        // at +0x19.
        assert_eq!(target(2, 0x10, 0x14), PLAYER_VEHICLE);
        let b = bytes(CHECKS[2].hex);
        assert_eq!(b[0x19..0x1b], [0x8a, 0x80]);
        assert_eq!(u32::from_le_bytes(b[0x1b..0x1f].try_into().unwrap()) as usize, VEHICLE_KIND);
    }

    /// Memory of our own standing in for the image (as `title_cheats`'
    /// tests have it): reserved as large as the offsets used, the pages
    /// written committed.
    struct Fake {
        base: usize,
    }

    impl Fake {
        fn new() -> Fake {
            // SAFETY: a reservation of our own.
            let base = unsafe { VirtualAlloc(std::ptr::null(), PLAYER_VEHICLE + 0x1000, MEM_RESERVE, PAGE_READWRITE) } as usize;
            assert_ne!(base, 0);
            Fake { base }
        }

        fn write(&self, at: usize, bytes: &[u8]) {
            let start = (self.base + at) & !0xfff;
            let end = (self.base + at + bytes.len() + 0xfff) & !0xfff;
            // SAFETY: inside our reservation; committed, then written.
            unsafe {
                assert!(!VirtualAlloc(start as *const _, end - start, MEM_COMMIT, PAGE_READWRITE).is_null());
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + at) as *mut u8, bytes.len());
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            // SAFETY: our reservation.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    /// Only the expected code is read; then no player, on foot and in a
    /// vehicle of a kind come from the globals.
    #[test]
    fn the_player_is_read_on_the_expected_code_only() {
        let fake = Fake::new();
        assert_eq!(verify(fake.base), Err("player ped"));
        for c in &CHECKS {
            fake.write(c.at, &bytes(c.hex));
        }
        assert_eq!(verify(fake.base), Ok(()));
        fake.write(CHECKS[2].at + 0x1b, &[0xfb]);
        assert_eq!(verify(fake.base), Err("vehicle kind"));

        fake.write(PLAYER_PED, &[0; 8]);
        fake.write(PLAYER_VEHICLE, &[0; 8]);
        assert_eq!(read_at(fake.base), PlayerState::Unknown("no player in the world yet"));
        let ped = vec![0u8; 0x100];
        fake.write(PLAYER_PED, &(ped.as_ptr() as u64).to_le_bytes());
        assert_eq!(read_at(fake.base), PlayerState::OnFoot);
        let mut vehicle = vec![0u8; 0x100];
        vehicle[VEHICLE_KIND] = 3;
        fake.write(PLAYER_VEHICLE, &(vehicle.as_ptr() as u64).to_le_bytes());
        assert_eq!(read_at(std::hint::black_box(fake.base)), PlayerState::InVehicle { kind: Some(3) });
        fake.write(PLAYER_VEHICLE, &[0; 8]);
        assert_eq!(read_at(std::hint::black_box(fake.base)), PlayerState::OnFoot);
        drop((ped, vehicle));
    }
}
