//! The controller the first-run setup sees (2026-12-22): which kind is
//! connected now, by the numbers Windows has for each game controller (raw
//! input's device list) and by XInput, which knows the Xbox ones. Nothing is
//! opened, held or written to: the engines read the controllers themselves.

/// The kinds told apart: what the setup asks goes by them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Pad {
    Other,
    Xbox,
    DualShock4,
    DualSense,
    DualSenseEdge,
}

impl Pad {
    /// Whether its triggers push back.
    pub(super) fn has_triggers(self) -> bool {
        matches!(self, Pad::DualSense | Pad::DualSenseEdge)
    }

    /// Whether it has the light a colour can be chosen for.
    pub(super) fn has_light(self) -> bool {
        self.has_triggers() || self == Pad::DualShock4
    }
}

const SONY: u32 = 0x054c;
const MICROSOFT: u32 = 0x045e;

/// The kind of the device `vendor`:`product` with the HID `usage` (4 a
/// joystick, 5 a gamepad) of the page of desktop controls; `None` for
/// anything that is no controller.
fn kind(vendor: u32, product: u32, page: u32, usage: u32) -> Option<Pad> {
    if page != 1 || !matches!(usage, 4 | 5) {
        return None;
    }
    match (vendor, product) {
        (SONY, 0x0ce6) => Some(Pad::DualSense),
        (SONY, 0x0df2) => Some(Pad::DualSenseEdge),
        (SONY, 0x05c4 | 0x09cc | 0x0ba0) => Some(Pad::DualShock4),
        (MICROSOFT, _) => Some(Pad::Xbox),
        // (Some mice and keyboards say they are a joystick too.)
        _ => (usage == 5).then_some(Pad::Other),
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Device {
    handle: *mut core::ffi::c_void,
    kind: u32,
}

/// `RIDI_DEVICEINFO`, and `RIM_TYPEHID` (winuser.h).
const DEVICE_INFO: u32 = 0x2000_000b;
const HID: u32 = 2;

// (By hand, as `controls.rs` has its own: the `windows-sys` feature that
// holds them is not turned on for this program.)
#[link(name = "user32")]
unsafe extern "system" {
    fn GetRawInputDeviceList(list: *mut Device, count: *mut u32, size: u32) -> u32;
    fn GetRawInputDeviceInfoW(device: *mut core::ffi::c_void, what: u32, data: *mut core::ffi::c_void, size: *mut u32) -> u32;
}
#[link(name = "xinput9_1_0")]
unsafe extern "system" {
    fn XInputGetState(slot: u32, state: *mut [u32; 4]) -> u32;
}

/// The controller connected now: of several, the one with the most to ask
/// about.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn look() -> Option<Pad> {
    const FAILED: u32 = u32::MAX;
    let entry = size_of::<Device>() as u32;
    let mut count = 0;
    // SAFETY: no list: only the number of devices is written.
    let asked = unsafe { GetRawInputDeviceList(std::ptr::null_mut(), &mut count, entry) };
    let mut list = vec![Device { handle: std::ptr::null_mut(), kind: 0 }; if asked == FAILED { 0 } else { count as usize + 8 }];
    count = list.len() as u32;
    // SAFETY: the list has room for `count` entries of the size given.
    let got = if list.is_empty() { 0 } else { unsafe { GetRawInputDeviceList(list.as_mut_ptr(), &mut count, entry) } };
    // (More devices than there was room for, connected this moment: the next
    // look a second later has them.)
    list.truncate(if got == FAILED { 0 } else { got as usize });
    let seen = list.iter().filter(|d| d.kind == HID).filter_map(|d| {
        // RID_DEVICE_INFO: its size, the type, then for a HID the vendor,
        // the product, the version, and the usage page and usage in one.
        let mut info = [0u32; 8];
        let mut size = size_of_val(&info) as u32;
        info[0] = size;
        // SAFETY: a device of the list; a buffer of the size given.
        let written = unsafe { GetRawInputDeviceInfoW(d.handle, DEVICE_INFO, info.as_mut_ptr().cast(), &mut size) };
        (written != FAILED && written > 0).then(|| kind(info[2], info[3], info[5] & 0xffff, info[5] >> 16)).flatten()
    });
    let xbox = (0..4).any(|slot| {
        let mut state = [0u32; 4];
        // SAFETY: XINPUT_STATE is 16 bytes, written on success.
        unsafe { XInputGetState(slot, &mut state) == 0 }
    });
    seen.chain(xbox.then_some(Pad::Xbox)).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_are_told_by_their_numbers() {
        assert_eq!(kind(0x054c, 0x0ce6, 1, 5), Some(Pad::DualSense));
        assert_eq!(kind(0x054c, 0x0df2, 1, 5), Some(Pad::DualSenseEdge));
        assert_eq!(kind(0x054c, 0x09cc, 1, 5), Some(Pad::DualShock4));
        assert_eq!(kind(0x045e, 0x0b12, 1, 5), Some(Pad::Xbox));
        assert_eq!(kind(0x2dc8, 0x3106, 1, 5), Some(Pad::Other));
        // A mouse, a keyboard, a keyboard that says it is a joystick, a
        // headset, and the DualSense's own other parts.
        for (vendor, product, page, usage) in [(0x046d, 0xc08b, 1, 2), (0x046d, 0xc31c, 1, 6), (0x3434, 0x0211, 1, 4), (0x054c, 0x0ce6, 0xc, 1), (0x045e, 0x0b12, 1, 6)] {
            assert_eq!(kind(vendor, product, page, usage), None, "{vendor:04x}:{product:04x} {page}/{usage}");
        }
        // Of two, the one with the most to ask about.
        assert_eq!([Pad::Xbox, Pad::DualSense, Pad::Other].into_iter().max(), Some(Pad::DualSense));
        assert!(Pad::DualSenseEdge.has_triggers() && !Pad::DualShock4.has_triggers() && Pad::DualShock4.has_light() && !Pad::Xbox.has_light());
    }

    /// The look itself runs on any PC, whatever is connected.
    #[test]
    fn looking_changes_nothing_and_comes_back() {
        let first = look();
        assert_eq!(look().is_some(), first.is_some());
    }
}
