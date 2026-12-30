//! 2026-12-30. `CMAC_TARGET_CENSUS=1` (off unless set), a measurement: the largest of the title's colour and
//! depth targets in use, once a minute, and whether what they are allowed to do is ever done. A target that
//! may be written through an unordered access view, or that two queues write, can cost the card its own
//! compression of it; one that never is could be made without.
//!
//! Counted where a list notes its use of a texture (`crate::host::HostList::uses`, which every use of the
//! title's passes: targets set, clears, copies, resolves and the views of draws and dispatches; and the
//! layer's own upscalers for the title's textures they read and write). Nothing is changed by it: no texture,
//! no list, no order. With the switch off a use costs one byte's load and nothing is kept. The lines come with
//! the session watch's each minute (`crate::sessionwatch`), so `CMAC_SESSION_WATCH=0` writes none.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::host::HostList;
use crate::resource::HostTexture;

const SWITCH: &str = "CMAC_TARGET_CENSUS";
/// Lines a minute.
const LINES: usize = 15;

// D3D12_RESOURCE_FLAGS.
const RENDER_TARGET: u32 = 0x1;
const DEPTH_STENCIL: u32 = 0x2;
const FLAGS: [(u32, &str); 6] = [
    (RENDER_TARGET, "render target"),
    (DEPTH_STENCIL, "depth"),
    (0x4, "unordered access"),
    (0x8, "no shader views"),
    (0x10, "cross adapter"),
    (0x20, "simultaneous access"),
];

// What a use asks (D3D12_RESOURCE_STATES), as `HostList::uses` is told it.
const UNORDERED_ACCESS: u32 = 0x8;
/// A target, unordered access, depth written, the destination of a copy or a resolve.
const WRITES: u32 = 0x4 | UNORDERED_ACCESS | 0x10 | 0x400 | 0x1000;

/// What [`Seen::ever`] holds.
const UNORDERED: u8 = 1;
const GRAPHICS_WROTE: u8 = 2;
const COMPUTE_WROTE: u8 = 4;

#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let on = cmac_core::switch::on(SWITCH);
    if state.swap(1 + u8::from(on), Relaxed) == 0 && on {
        crate::also_each_minute(minute);
        tracing::info!("target census ({SWITCH}): the largest colour and depth targets in use are written once a minute");
    }
    on
}

/// What was seen of one target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seen {
    ever: u8,
    /// A list used it since the last lines.
    lately: bool,
}

impl Seen {
    fn note(&mut self, wanted: u32, compute: bool) {
        self.lately = true;
        if wanted & UNORDERED_ACCESS != 0 {
            self.ever |= UNORDERED;
        }
        if wanted & WRITES != 0 {
            self.ever |= if compute { COMPUTE_WROTE } else { GRAPHICS_WROTE };
        }
    }
}

/// The targets by their host copy's address, which no other gets while the weak hold stands.
static TARGETS: Mutex<Option<HashMap<usize, (Weak<HostTexture>, Seen)>>> = Mutex::new(None);

fn is_target(flags: u32) -> bool {
    flags & (RENDER_TARGET | DEPTH_STENCIL) != 0
}

/// `list` uses `copy` in a way that needs the legacy state `wanted`.
#[cold]
#[inline(never)]
pub(crate) fn used(list: &HostList, copy: &Arc<HostTexture>, wanted: u32) {
    if !is_target(copy.flags()) {
        return;
    }
    let mut targets = TARGETS.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, seen) = targets
        .get_or_insert_default()
        .entry(Arc::as_ptr(copy) as usize)
        .or_insert_with(|| (Arc::downgrade(copy), Seen::default()));
    seen.note(wanted, list.on_compute());
}

/// One target as its line tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    size: [u64; 3],
    mips: u16,
    samples: u32,
    format: i32,
    flags: u32,
    bytes: u64,
    ever: u8,
}

/// The largest `most` of `all`, the largest first.
fn largest(mut all: Vec<Target>, most: usize) -> Vec<Target> {
    all.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    all.truncate(most);
    all
}

fn line(at: usize, of: usize, t: &Target) -> String {
    let [width, height, slices] = t.size;
    let flags: Vec<&str> = FLAGS.iter().filter(|(bit, _)| t.flags & bit != 0).map(|&(_, name)| name).collect();
    let unordered = match (t.ever & UNORDERED != 0, t.flags & DEPTH_STENCIL != 0) {
        (false, _) => "never",
        (true, false) => "yes",
        // (`crate::resource`'s `Twin`: no depth texture of the host's takes such a view.)
        (true, true) => "yes, through a colour twin",
    };
    let written = match (t.ever & GRAPHICS_WROTE != 0, t.ever & COMPUTE_WROTE != 0) {
        (false, false) => "no queue",
        (true, false) => "the graphics queue",
        (false, true) => "the compute queue",
        (true, true) => "both queues",
    };
    format!(
        "target census ({SWITCH}) {at} of {of}: {width}x{height}x{slices}, {} mips, {} samples, format {}, flags {:#x} ({}), {} bytes; \
         used through an unordered access view: {unordered}; written on {written}",
        t.mips,
        t.samples,
        t.format,
        t.flags,
        flags.join(", "),
        t.bytes,
    )
}

/// The minute's lines, for the targets a list used since the last (`crate::also_each_minute`, which has no
/// line of its own to write here).
fn minute() -> Option<String> {
    let mut lately: Vec<(Arc<HostTexture>, u8)> = Vec::new();
    {
        let mut targets = TARGETS.lock().unwrap_or_else(PoisonError::into_inner);
        targets.get_or_insert_default().retain(|_, (copy, seen)| {
            let Some(copy) = copy.upgrade() else { return false };
            if std::mem::take(&mut seen.lately) {
                lately.push((copy, seen.ever));
            }
            true
        });
    }
    let of = lately.len();
    let all = lately
        .iter()
        .map(|(copy, ever)| {
            // SAFETY: a plain query on a live resource.
            let d = unsafe { copy.texture.GetDesc() };
            Target {
                size: [d.Width, u64::from(d.Height), u64::from(d.DepthOrArraySize)],
                mips: d.MipLevels,
                samples: d.SampleDesc.Count,
                format: d.Format.0,
                flags: d.Flags.0 as u32,
                bytes: copy.host_bytes(),
                ever: *ever,
            }
        })
        .collect();
    for (at, target) in largest(all, LINES).iter().enumerate() {
        tracing::info!("{}", line(at + 1, of, target));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(bytes: u64, flags: u32, ever: u8) -> Target {
        Target { size: [3840, 2160, 1], mips: 1, samples: 1, format: 26, flags, bytes, ever }
    }

    #[test]
    fn a_use_is_noted_by_what_it_asks_and_by_its_queue() {
        let mut seen = Seen::default();
        // Read by shaders, copied out of: in use, and nothing else.
        for read in [0x40, 0x80, 0xc0, 0x800, 0x20] {
            seen.note(read, true);
        }
        assert_eq!(seen, Seen { ever: 0, lately: true });
        for write in [0x4, 0x10, 0x400, 0x1000] {
            let mut seen = Seen::default();
            seen.note(write, false);
            assert_eq!(seen.ever, GRAPHICS_WROTE, "{write:#x}");
        }
        seen.note(0x4, false);
        seen.note(0x8, true);
        assert_eq!(seen.ever, UNORDERED | GRAPHICS_WROTE | COMPUTE_WROTE);
        // What was ever done stays when the minute is told.
        seen.lately = false;
        seen.note(0x80, false);
        assert_eq!(seen, Seen { ever: UNORDERED | GRAPHICS_WROTE | COMPUTE_WROTE, lately: true });
    }

    #[test]
    fn only_colour_and_depth_targets_are_counted() {
        assert!(is_target(0x1) && is_target(0x5) && is_target(0x2) && is_target(0x25));
        assert!(!is_target(0) && !is_target(0x4) && !is_target(0x24));
    }

    #[test]
    fn the_fifteen_largest_are_told_the_largest_first() {
        let all: Vec<Target> = (0..40).map(|i| target(i * 7 % 40, 1, 0)).collect();
        let told: Vec<u64> = largest(all, LINES).iter().map(|t| t.bytes).collect();
        assert_eq!(told, (25..40).rev().collect::<Vec<u64>>());
        assert_eq!(largest(vec![target(3, 1, 0)], LINES).len(), 1);
    }

    #[test]
    fn a_line_says_size_format_flags_bytes_and_both_answers() {
        assert_eq!(
            line(1, 143, &target(33_554_432, 0x5, GRAPHICS_WROTE)),
            "target census (CMAC_TARGET_CENSUS) 1 of 143: 3840x2160x1, 1 mips, 1 samples, format 26, flags 0x5 (render target, \
             unordered access), 33554432 bytes; used through an unordered access view: never; written on the graphics queue"
        );
        let both = line(2, 2, &target(8, 0x21, UNORDERED | GRAPHICS_WROTE | COMPUTE_WROTE));
        assert!(both.contains("(render target, simultaneous access)"), "{both}");
        assert!(both.ends_with("used through an unordered access view: yes; written on both queues"), "{both}");
        let depth = line(1, 1, &target(8, 0x2, UNORDERED | COMPUTE_WROTE));
        assert!(depth.ends_with("yes, through a colour twin; written on the compute queue"), "{depth}");
        assert!(line(1, 1, &target(8, 0x1, 0)).ends_with("never; written on no queue"));
    }
}
