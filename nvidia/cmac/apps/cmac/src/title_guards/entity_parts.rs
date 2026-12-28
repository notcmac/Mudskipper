//! Two questions the title asks about a part of an entity that may not be there.
//!
//! An entity's parts are looked up when they are needed. Two short functions use what
//! the lookup gives without a look at whether it gave anything, and end the game with a
//! read near address 0 when the entity has no such part (any more): is the part inactive
//! (`+0x69af23`), and is a ped writhing on the ground (`+0x44f41a4`). Without the part
//! the answers are now yes and no, which is what an entity gets that has nothing to do
//! there. With it nothing changes.

use super::site::{self, Site};

/// `test byte ptr [rax+20h], 1; sete al`: whether the part is inactive.
const INACTIVE: Site = Site { at: 0x69_AF23, bytes: &[0xF6, 0x40, 0x20, 0x01, 0x0F, 0x94, 0xC0] };
/// `mov al, [rax+0E5Dh]; and al, 40h; shr al, 6`: whether the ped writhes.
const WRITHING: Site =
    Site { at: 0x44F_41A4, bytes: &[0x8A, 0x80, 0x5D, 0x0E, 0x00, 0x00, 0x24, 0x40, 0xC0, 0xE8, 0x06] };
/// What [`place`] compares, and puts its calls over.
pub(super) const SITES: [&Site; 2] = [&INACTIVE, &WRITHING];
/// The bytes of the first instruction of each, the one that reads the part.
const READS: [u8; 2] = [4, 6];

/// The title's instructions, without the first, `read` bytes long, when there is no part.
/// rax is 0 then and the zero flag set: `sete al` makes it 1, and the `and` and `shr`
/// leave it 0.
fn stub(site: &Site, read: u8) -> Vec<u8> {
    let mut stub = vec![0x48, 0x85, 0xC0, 0x74, read]; // test rax, rax; jz behind the read
    stub.extend(site.bytes);
    stub.push(0xC3); // ret
    stub
}

/// Compares both places, and then puts a call of its stub in each.
///
/// # Safety
/// `base` is a mapped image that reaches past both, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    for (site, read) in SITES.into_iter().zip(READS) {
        // SAFETY: whole instructions, compared above, that no branch enters but at the first.
        // The stub changes what they change, rax and the flags. Each works without the other.
        unsafe { cmac_loader::call_stub(base + site.at, site.bytes, &stub(site, read)) }
            .map_err(|e| format!("+{:#x}: {e}", site.at))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn a_stub_jumps_over_the_read_alone() {
        for (site, read) in SITES.into_iter().zip(READS) {
            let code = stub(site, read);
            assert!(code.len() <= 48);
            assert_eq!(&code[5..5 + site.bytes.len()], site.bytes);
            assert_eq!(code.last(), Some(&0xC3));
        }
        assert_eq!(INACTIVE.bytes[4..], [0x0F, 0x94, 0xC0]);
        assert_eq!(WRITHING.bytes[6..], [0x24, 0x40, 0xC0, 0xE8, 0x06]);
    }

    /// The title's instructions as a function of the part's address, which answers in al.
    type Ask = extern "system" fn(*const u8) -> u8;

    #[test]
    fn a_part_answers_as_before_and_none_is_inactive_and_does_not_writhe() {
        let image = Image::new(&SITES);
        let [inactive, writhing] = SITES.map(|site| {
            // sub rsp, 28h; mov rax, rcx
            let before = [0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xC8];
            image.write(site.at - before.len(), &before);
            // add rsp, 28h; ret
            image.write(site.at + site.bytes.len(), &[0x48, 0x83, 0xC4, 0x28, 0xC3]);
            // SAFETY: the code just written, for this signature.
            unsafe { std::mem::transmute::<usize, Ask>(image.base + site.at - before.len()) }
        });
        let every = || {
            for flags in 0..=u8::MAX {
                let mut part = vec![!flags; 0xE60];
                (part[0x20], part[0xE5D]) = (flags, flags);
                assert_eq!(inactive(part.as_ptr()), u8::from(flags & 1 == 0), "{flags:#x}");
                assert_eq!(writhing(part.as_ptr()), flags >> 6 & 1, "{flags:#x}");
            }
        };
        every();
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        every();
        // Before, these read addresses 20h and 0E5Dh.
        assert_eq!((inactive(std::ptr::null()), writhing(std::ptr::null())), (1, 0));
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
