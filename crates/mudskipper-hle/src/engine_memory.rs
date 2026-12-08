//! The game side's memory events, told to both graphics engines: the old
//! one (`mudskipper-gpu`) and the new AMD one (`mudskipper-amd`), which acts
//! on them only when it is the engine of the run (`MUD_AMD_ENGINE=new`).
//!
//! Remaps hold both engines' remap locks (the old engine's first, always in
//! that order), so neither engine reads title memory half remapped.

/// Held while what title memory shows changes.
#[must_use]
pub(crate) fn remapping() -> impl Sized {
    (mudskipper_gpu::title_memory_remapping(), mudskipper_amd::memory::remapping())
}

pub(crate) fn remapped(at: usize, len: usize) {
    mudskipper_gpu::title_memory_remapped(at, len);
    mudskipper_amd::memory::remapped(at, len);
}

pub(crate) fn unmapping(at: usize, len: usize) {
    mudskipper_gpu::title_memory_unmapping(at, len);
    mudskipper_amd::memory::unmapping(at, len);
}

pub(crate) fn freed(at: usize, len: usize) {
    mudskipper_gpu::title_memory_freed(at, len);
    mudskipper_amd::memory::freed(at, len);
}

/// Diagnostics only (the old engine's counting of landed bytes).
#[cfg(feature = "diagnostics")]
pub(crate) fn landed(at: usize, len: usize) {
    mudskipper_gpu::title_memory_landed(at, len);
}

/// The kernel writes (or wrote) `[at, at + len)` for a file read.
pub(crate) fn kernel_will_write(at: usize, len: usize) {
    mudskipper_gpu::kernel_will_write(at, len);
    mudskipper_amd::memory::written(at, len);
}

pub(crate) fn written(at: usize, len: usize, pages: bool) {
    mudskipper_gpu::title_memory_written(at, len, pages);
    mudskipper_amd::memory::written(at, len);
}
