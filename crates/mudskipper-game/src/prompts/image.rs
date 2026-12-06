// Ported from larp (GPL-3.0), https://github.com/gamingwithhomie/larp at commit deb2a0d,
// crates/larp-loader/src/windows.rs (`LoadedImage::code_address`, `read_pointer`,
// `write_pointer`, `in_code`, `pointer_slot`, `SlotError`, `write_slot`). Mudskipper's
// own loader is left as it is: the runner hands this the mapped image's base, size and
// sections.

//! The mapped title image as the prompt hook sees it: where its code is, and
//! the pointer slots it may read and write before the title runs.

use std::ffi::c_void;

use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

/// One section of the mapped image.
#[derive(Debug, Clone, Copy)]
pub struct Section {
    pub rva: u32,
    pub virtual_size: u32,
    /// The section header's flags (`IMAGE_SCN_*`).
    pub characteristics: u32,
}

/// The mapped image of the title.
#[derive(Debug, Clone)]
pub struct LoadedImage {
    base: usize,
    size_of_image: u32,
    sections: Vec<Section>,
}

impl LoadedImage {
    /// The image mapped at `base`, `size_of_image` long, with these sections.
    pub fn new(base: usize, size_of_image: u32, sections: Vec<Section>) -> Self {
        Self {
            base,
            size_of_image,
            sections,
        }
    }

    pub fn base(&self) -> usize {
        self.base
    }

    fn in_code(&self, rva: u32, len: u32) -> Option<bool> {
        const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
        let end = rva.checked_add(len)?;
        self.sections
            .iter()
            .find(|section| {
                let section_end = section.rva.checked_add(section.virtual_size);
                rva >= section.rva && section_end.is_some_and(|section_end| end <= section_end)
            })
            .map(|section| section.characteristics & SCN_MEM_EXECUTE != 0)
    }

    fn pointer_slot(&self, rva: u32) -> Result<*mut usize, SlotError> {
        if !rva
            .checked_add(8)
            .is_some_and(|end| end <= self.size_of_image)
        {
            return Err(SlotError::OutsideImage { rva });
        }
        if !rva.is_multiple_of(8) {
            return Err(SlotError::Misaligned { rva });
        }
        if self.in_code(rva, 8) != Some(false) {
            return Err(SlotError::NotData { rva });
        }
        Ok((self.base + rva as usize) as *mut usize)
    }

    /// The address of the code at `rva`, in a code section.
    pub fn code_address(&self, rva: u32) -> Result<usize, SlotError> {
        if rva >= self.size_of_image {
            return Err(SlotError::OutsideImage { rva });
        }
        if self.in_code(rva, 1) != Some(true) {
            return Err(SlotError::NotCode { rva });
        }
        Ok(self.base + rva as usize)
    }

    /// The pointer in the slot at `rva`, read before a hook is placed there.
    ///
    /// # Safety
    /// No title thread runs yet, and the slot's page is readable.
    pub unsafe fn read_pointer(&self, rva: u32) -> Result<usize, SlotError> {
        let slot = self.pointer_slot(rva)?;
        // SAFETY: inside the image's data, per `pointer_slot`; readable per the caller.
        Ok(unsafe { slot.read_volatile() })
    }

    /// Puts `pointer` in the slot at `rva`, for a hook placed before the
    /// title runs.
    ///
    /// # Safety
    /// No title thread runs yet.
    pub unsafe fn write_pointer(&self, rva: u32, pointer: usize) -> Result<(), SlotError> {
        let slot = self.pointer_slot(rva)?;
        // SAFETY: inside the image's data, per `pointer_slot`.
        unsafe { write_slot(slot, rva, pointer) }
    }
}

/// Why an address in an image could not be used for a hook.
#[derive(Debug, thiserror::Error)]
pub enum SlotError {
    #[error("{rva:#x} is outside the image")]
    OutsideImage { rva: u32 },
    #[error("the pointer slot at {rva:#x} is not 8-byte aligned")]
    Misaligned { rva: u32 },
    #[error("the pointer slot at {rva:#x} is not in a data section")]
    NotData { rva: u32 },
    #[error("{rva:#x} is not in a code section")]
    NotCode { rva: u32 },
    #[error("the page of the slot at {rva:#x} could not be made writable: {error}")]
    Unwritable { rva: u32, error: std::io::Error },
}

unsafe fn write_slot(slot: *mut usize, rva: u32, value: usize) -> Result<(), SlotError> {
    let mut old = 0;
    // SAFETY: the slot is inside the mapped image.
    if unsafe { VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old) } == 0 {
        return Err(SlotError::Unwritable {
            rva,
            error: std::io::Error::last_os_error(),
        });
    }
    // SAFETY: writable now.
    unsafe { slot.write_volatile(value) };
    let mut ignored = 0;
    // SAFETY: the same page, its protection put back.
    unsafe { VirtualProtect(slot as *const c_void, 8, old, &mut ignored) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LoadedImage, Section, SlotError};

    const CODE: u32 = 0x6000_0020;
    const DATA: u32 = 0x4000_0040;

    fn image() -> LoadedImage {
        LoadedImage::new(
            0x1_4000_0000,
            0x3000,
            vec![
                Section { rva: 0x1000, virtual_size: 0x1000, characteristics: CODE },
                Section { rva: 0x2000, virtual_size: 0x1000, characteristics: DATA },
            ],
        )
    }

    #[test]
    fn code_is_found_only_in_code_sections() {
        let image = image();
        assert_eq!(image.code_address(0x1010).unwrap(), 0x1_4000_1010);
        assert!(matches!(image.code_address(0x2010), Err(SlotError::NotCode { .. })));
        assert!(matches!(image.code_address(0x3000), Err(SlotError::OutsideImage { .. })));
    }

    #[test]
    fn slots_are_aligned_data_inside_the_image() {
        let image = image();
        assert!(image.pointer_slot(0x2008).is_ok());
        assert!(matches!(image.pointer_slot(0x2004), Err(SlotError::Misaligned { .. })));
        assert!(matches!(image.pointer_slot(0x1008), Err(SlotError::NotData { .. })));
        assert!(matches!(image.pointer_slot(0x2ffc), Err(SlotError::OutsideImage { .. })));
    }
}
