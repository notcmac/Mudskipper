//! 2026-12-17. Use the actual hit map so arrows and gamepads follow the
//! layout in every language and scale. Read only the foreground window.
use super::*;
use std::cell::Cell;

pub(super) const POLL: usize = 7;

thread_local! {
    static FOCUS: Cell<Option<Hit>> = const { Cell::new(None) };
    static LAST: Cell<(u32,u64)> = const { Cell::new((0,0)) };
    static SCAN: Cell<u64> = const { Cell::new(0) };
}

pub(super) fn clear() {
    FOCUS.set(None)
}

/// What the keys' focus is on (2026-12-18, for the Play settings menu).
pub(super) fn focused() -> Option<Hit> {
    FOCUS.get()
}

/// Puts the keys' focus on `hit` (2026-12-18, the Play settings menu).
pub(super) fn focus(hit: Hit) {
    FOCUS.set(Some(hit))
}

pub(super) fn ring(ui: &mut Ui) {
    if let Some(at) = FOCUS.get().and_then(|hit| ui.region(hit)) {
        ui.c.stroke_round_argb(at, 8, 2., 0xff87efff)
    }
}

fn allowed(hit: Hit) -> bool {
    if hub::modal() {
        matches!(hit, Hit::Own(Own::Answer(_)))
    } else {
        !matches!(hit, Hit::Own(Own::Thumb(_) | Own::Answer(_)))
    }
}

fn centre([x, y, w, h]: Rect) -> (i32, i32) {
    (x + w / 2, y + h / 2)
}

fn next(items: &[kit::Region], current: Option<Hit>, key: usize) -> Option<Hit> {
    let source = items
        .iter()
        .find(|r| Some(r.hit) == current && allowed(r.hit));
    let mut choices = items.iter().filter(|r| allowed(r.hit));
    let Some(source) = source else {
        // The dock is a safe and obvious starting point. Never default to
        // committing a dialog's affirmative choice.
        return choices
            .clone()
            .find(|r| matches!(r.hit, Hit::Own(Own::Nav(_) | Own::Answer(IDNO | IDCANCEL))))
            .or_else(|| choices.next_back())
            .map(|r| r.hit);
    };
    let (x, y) = centre(source.at);
    choices
        .filter_map(|r| {
            let (a, b) = centre(r.at);
            let (along, side) = match key {
                0x25 => (x - a, y - b),
                0x26 => (y - b, x - a),
                0x27 => (a - x, y - b),
                _ => (b - y, x - a),
            };
            (along > 0).then_some((along + side.abs() * 3, r.hit))
        })
        .min_by_key(|r| r.0)
        .map(|r| r.1)
}

pub(super) fn key(window: HWND, key: usize) -> bool {
    if OPENING.load(Ordering::Relaxed) != OPEN_IN {
        return false;
    }
    match key {
        0x25..=0x28 => {
            let to = next(kit_tables().regions(), FOCUS.get(), key);
            if let Some(to) = to {
                FOCUS.set(Some(to))
            }
        }
        0x21 | 0x22 => {
            let (x, y) = centre(page_area());
            kit_tables().wheel(x, y, if key == 0x21 { -180 } else { 180 }, now_ms());
            clear();
        }
        13 | 32 => {
            let Some(hit) = FOCUS.get() else { return false };
            let region = kit_tables()
                .regions()
                .iter()
                .find(|r| r.hit == hit && allowed(hit))
                .copied();
            if let Some(region) = region {
                clicked(window, hit, centre(region.at).1, false);
            } else {
                clear()
            }
        }
        _ => return false,
    }
    again(window);
    true
}

// Windows 10 and later provide both interfaces. Do not initialize a
// second copy of the game's input runtime or issue controller writes.
// 2026-12-17. Use the system compatibility DLL, never a game-side input proxy.
#[link(name = "xinput9_1_0")]
unsafe extern "system" {
    fn XInputGetState(slot: u32, state: *mut [u32; 4]) -> u32;
}
#[link(name = "winmm")]
unsafe extern "system" {
    fn joyGetPosEx(slot: u32, state: *mut [u32; 13]) -> u32;
}

fn buttons() -> Option<u32> {
    let mut pad = [0u32; 4];
    // SAFETY: XINPUT_STATE is 16 bytes, DWORD aligned, written on success.
    for slot in 0..4 {
        if unsafe { XInputGetState(slot, &mut pad) } == 0 {
            let mut keys = pad[1] & 0xffff;
            if pad[1] >> 24 > 128 {
                keys |= 0x40
            }
            if (pad[1] >> 16) & 255 > 128 {
                keys |= 0x80
            }
            let x = pad[2] as i16;
            let y = (pad[2] >> 16) as i16;
            if x < -19000 {
                keys |= 4
            } else if x > 19000 {
                keys |= 8
            }
            if y < -19000 {
                keys |= 2
            } else if y > 19000 {
                keys |= 1
            }
            return Some(keys);
        }
    }
    let mut joy = [0u32; 13];
    joy[0] = 52;
    joy[1] = 0xc3;
    // SAFETY: JOYINFOEX is 13 DWORDs. Read only the requested fields.
    for slot in 0..4 {
        if unsafe { joyGetPosEx(slot, &mut joy) } == 0 {
            let mut keys = match joy[10] {
                0 => 1,
                9000 => 8,
                18000 => 2,
                27000 => 4,
                _ => 0,
            };
            for (bit, key) in [
                (2, 0x1000),
                (4, 0x2000),
                (16, 0x100),
                (32, 0x200),
                (64, 0x80),
                (128, 0x40),
            ] {
                if joy[8] & bit != 0 {
                    keys |= key
                }
            }
            if joy[2] < 13000 {
                keys |= 4
            } else if joy[2] > 52000 {
                keys |= 8
            }
            if joy[3] < 13000 {
                keys |= 1
            } else if joy[3] > 52000 {
                keys |= 2
            }
            return Some(keys);
        }
    }
    None
}

pub(super) fn poll(window: HWND) {
    let now = now_ms();
    // SAFETY: the foreground window is borrowed only for this comparison.
    if PLAYING.load(Ordering::Relaxed)
        || now < SCAN.get()
        || unsafe { GetForegroundWindow() } != window
    {
        return;
    }
    let Some(keys) = buttons() else {
        SCAN.set(now + 1200);
        LAST.set((0, 0));
        return;
    };
    let (last, repeat) = LAST.get();
    let changed = if keys != last {
        LAST.set((keys, now + 420));
        keys & !last
    } else if now >= repeat {
        LAST.set((keys, now + 145));
        keys & 0xcf
    } else {
        return;
    };
    for (flag, vk) in [
        (1, 0x26),
        (2, 0x28),
        (4, 0x25),
        (8, 0x27),
        (0x40, 0x22),
        (0x80, 0x21),
        (0x100, 0x51),
        (0x200, 0x45),
        (0x1000, 13),
        (0x2000, 27),
    ] {
        if changed & flag != 0 {
            // SAFETY: post a key, never a pointer. No action may hold a
            // reference into the paint tables when a dialog takes focus.
            unsafe {
                PostMessageW(window, WM_KEYDOWN, vk, 0);
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrows_favour_same_row_and_stop_at_edges() {
        let row = [(10, 4), (60, 4), (20, 38)]
            .into_iter()
            .enumerate()
            .map(|(i, (x, y))| kit::Region {
                hit: Hit::Page(i as _),
                at: [x, y, 18, 18],
            })
            .collect::<Vec<_>>();
        assert_eq!(next(&row, Some(Hit::Page(0)), 0x27), Some(Hit::Page(1)));
        assert_eq!(next(&row, Some(Hit::Page(0)), 0x28), Some(Hit::Page(2)));
        assert_eq!(next(&row, Some(Hit::Page(0)), 0x25), None);
    }
}
