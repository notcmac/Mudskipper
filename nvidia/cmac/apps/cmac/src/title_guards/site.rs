//! What the guards behind `CMAC_TITLE_CRASH_GUARDS` share: the comparison of the
//! title's code before any of it changes, and memory laid out as the title's image
//! for their tests.

/// Code of the title: its offset in the image, and its bytes.
pub(crate) struct Site {
    pub(crate) at: usize,
    pub(crate) bytes: &'static [u8],
}

/// Compares all of `sites` with the image, before a guard writes to any of them.
///
/// # Safety
/// `base` is a mapped image that reaches past every site.
pub(crate) unsafe fn compare(base: usize, sites: &[&Site]) -> Result<(), String> {
    for site in sites {
        // SAFETY: inside the image, by the contract.
        if unsafe { std::slice::from_raw_parts((base + site.at) as *const u8, site.bytes.len()) } != site.bytes {
            return Err(format!("+{:#x} is not the code this guard was written for", site.at));
        }
    }
    Ok(())
}

/// Compares `len` bytes at `at`, a whole function, by their FNV-1a (64 bits).
///
/// # Safety
/// `base` is a mapped image that reaches past them.
pub(crate) unsafe fn compare_whole(base: usize, at: usize, len: usize, hash: u64) -> Result<(), String> {
    // SAFETY: inside the image, by the contract.
    let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) };
    let found = found.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    if found == hash { Ok(()) } else { Err(format!("+{at:#x} is not the code this guard was written for")) }
}

/// Whether a count is one to say in the log: 1, 2, 4, 8, ...
pub(crate) fn to_say(count: u64) -> bool {
    count.is_power_of_two()
}

/// A jump to `ours` from anywhere: `jmp [rip+0]`, and the address behind it.
pub(crate) fn jump(ours: usize) -> [u8; 14] {
    let mut code = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    code[6..].copy_from_slice(&(ours as u64).to_le_bytes());
    code
}

/// Where the direct call or jump at `at` in `site` goes.
#[cfg(test)]
pub(crate) fn goes_to(site: &Site, at: usize) -> usize {
    let distance = i32::from_le_bytes(site.bytes[at + 1..at + 5].try_into().unwrap());
    (site.at + at + 5).wrapping_add_signed(distance as isize)
}

/// The bytes that will be mapped `at`, from the file of the player's own program.
#[cfg(test)]
pub(crate) fn in_file(file: &[u8], at: usize, len: usize) -> &[u8] {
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

/// Memory laid out as the title's image: only the pages that are written exist.
#[cfg(test)]
pub(crate) mod image {
    use super::Site;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc, VirtualFree,
    };

    /// Past every offset the guards name.
    pub const SIZE: usize = 0xB00_0000;

    pub struct Image {
        pub base: usize,
    }

    impl Image {
        pub fn new(sites: &[&Site]) -> Self {
            // SAFETY: addresses kept for this test alone.
            let base = unsafe { VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE, PAGE_NOACCESS) } as usize;
            assert_ne!(base, 0);
            let image = Self { base };
            for site in sites {
                image.write(site.at, site.bytes);
            }
            image
        }

        pub fn write(&self, at: usize, bytes: &[u8]) {
            assert!(at + bytes.len() <= SIZE);
            // SAFETY: inside the addresses kept above; the pages of these bytes are made
            // first (making one again changes nothing).
            unsafe {
                let made = VirtualAlloc((self.base + at) as *const _, bytes.len(), MEM_COMMIT, PAGE_EXECUTE_READWRITE);
                assert!(!made.is_null());
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + at) as *mut u8, bytes.len());
            }
        }

        /// Bytes that were written before.
        pub fn read(&self, at: usize, len: usize) -> Vec<u8> {
            // SAFETY: made in `write`.
            unsafe { std::slice::from_raw_parts((self.base + at) as *const u8, len) }.to_vec()
        }

        /// With any one byte of `sites` changed, `place` refuses and changes nothing at any
        /// of them. What `place` writes must lie in `sites`.
        pub fn refuses_other_code(&self, sites: &[&Site], place: unsafe fn(usize) -> Result<(), String>) {
            let all = || sites.iter().map(|s| self.read(s.at, s.bytes.len())).collect::<Vec<_>>();
            for site in sites {
                for n in 0..site.bytes.len() {
                    let at = site.at + n;
                    let was = self.read(at, 1)[0];
                    self.write(at, &[was ^ 1]);
                    let before = all();
                    // SAFETY: the code of the test's own image, which nothing runs now.
                    let why = unsafe { place(self.base) }.expect_err("another build's code");
                    assert!(why.contains("not the code"), "+{at:#x}: {why}");
                    assert_eq!(all(), before, "+{at:#x}");
                    self.write(at, &[was]);
                }
            }
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            // SAFETY: made in `new`, and nothing runs in it any more.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }
}
