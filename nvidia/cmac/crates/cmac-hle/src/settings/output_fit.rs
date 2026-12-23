//! The output size where nothing asks for one, or where one asked for cannot
//! be made: what the title's settings block is given then (vodka v0.9.0's
//! `settle_output` and `ui_layout`, skuza-oss/vodka, GPL-3.0-or-later;
//! 2026-12-22).
//!
//! - Nothing asked for ([`when_sized`]): the title starts at the size of its
//!   own save. The console's own size is left alone. Any other has the 4K
//!   interface plane put beside it and the pool of the back buffers sized
//!   for both; one the title does not list becomes the listed size inside it.
//! - A size asked for whose edits did not go in ([`hold`]): the listed size
//!   inside it is given in its place at every apply.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use cmac_game::output_sizes::{listed_within, title_lists};
use cmac_game::settings::Kind;

use super::{read, write};

/// Where the block has the interface plane's flag and size, and the output's
/// size (`put`'s offsets).
const UI_ON: usize = 0x638;
const UI_SIZE: [usize; 2] = [0x63C, 0x640];
const OUTPUT: [usize; 2] = [0x654, 0x658];

type Size = (u32, u32);

/// The size held in place of the one asked for; 0: none.
static HELD: AtomicU64 = AtomicU64::new(0);
/// The size the title's own save runs at with a 4K interface plane; 0: none.
static OWN: AtomicU64 = AtomicU64::new(0);
/// Sizes the back buffers' pool for the title's own size; false where the
/// console's own does.
static SIZED: OnceLock<Box<dyn Fn(Size) -> bool + Send + Sync>> = OnceLock::new();

fn packed((w, h): Size) -> u64 {
    u64::from(w) << 32 | u64::from(h)
}

fn unpacked(v: u64) -> Option<Size> {
    (v != 0).then_some(((v >> 32) as u32, v as u32))
}

/// Runs at `size` whatever size is asked for: its edits did not go in.
pub fn hold(size: Size) {
    HELD.store(packed(size), Ordering::Relaxed);
}

/// `asked`, or the size held in its place.
pub(super) fn in_place_of(asked: Size) -> Size {
    unpacked(HELD.load(Ordering::Relaxed)).unwrap_or(asked)
}

/// Nothing asks for an output size this run: `pool` is given the size of the
/// title's own save before the title makes its back buffers.
pub fn when_sized(pool: impl Fn(Size) -> bool + Send + Sync + 'static) {
    let _ = SIZED.set(Box::new(pool));
}

/// The size the title's save of `saved` runs at: it, or the listed size
/// inside it.
fn settled(saved: Size) -> Option<Size> {
    (saved.0 != 0 && saved.1 != 0).then(|| if title_lists(saved) { saved } else { listed_within(saved.0, saved.1) })
}

/// At every apply of the title's settings where nothing asks for a size.
///
/// # Safety
/// `block` is the title's settings block, writable, and not read by another
/// thread meanwhile.
pub(super) unsafe fn own(block: *mut u8, first: bool) {
    let Some(pool) = SIZED.get() else { return };
    // SAFETY: the caller's block; the offsets lie inside it.
    let at = |offset: usize| unsafe { read(block, offset, Kind::U32) } as u32;
    if first {
        let saved = (at(OUTPUT[0]), at(OUTPUT[1]));
        if let Some(size) = settled(saved) {
            let sized = pool(size);
            if size != saved {
                println!("resolution     the game's save asks for {}x{}, which it does not list: {}x{} instead", saved.0, saved.1, size.0, size.1);
            }
            if sized || size != saved {
                OWN.store(packed(size), Ordering::Relaxed);
            }
        }
    }
    let Some((w, h)) = unpacked(OWN.load(Ordering::Relaxed)) else { return };
    // SAFETY: as above, and writable (the caller).
    unsafe {
        write(block, OUTPUT[0], Kind::U32, f64::from(w));
        write(block, OUTPUT[1], Kind::U32, f64::from(h));
        if (w, h) != (3840, 2160) {
            write(block, UI_ON, Kind::Bool, 1.0);
            write(block, UI_SIZE[0], Kind::U32, 3840.0);
            write(block, UI_SIZE[1], Kind::U32, 2160.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_the_title_does_not_list_runs_at_the_listed_size_inside_it() {
        assert_eq!(settled((0, 0)), None);
        assert_eq!(settled((3840, 2160)), Some((3840, 2160)));
        assert_eq!(settled((2560, 1440)), Some((2560, 1440)));
        assert_eq!(settled((3440, 1440)), Some((2560, 1440)));
        assert_eq!(settled((2560, 1600)), Some((2560, 1440)));
        assert_eq!(unpacked(packed((2560, 1440))), Some((2560, 1440)));
    }
}