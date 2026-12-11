//! The overlay's input: the title's window procedure asks [`message`] first
//! (`mudskipper_hle::modules::lifecycle`, and the window of ours when the title
//! made none). F1, F3 and F5 are taken there; while the menu is open every
//! keyboard and mouse message is kept from the title and queued for egui,
//! and the cursor is the arrow (or what egui asks for).
//!
//! Without a window procedure of ours in front (no message seen yet) the
//! presenting thread looks at the keys and the cursor itself ([`poll`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// A message of the window, kept for the next egui frame. Positions are
/// shares of the client area (0..1), as the picture may be scaled to it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Raw {
    Moved([f32; 2]),
    Button {
        at: [f32; 2],
        button: u8,
        pressed: bool,
    },
    Wheel([f32; 2]),
    Key {
        vk: u16,
        pressed: bool,
        repeat: bool,
    },
    Text(String),
    Gone,
}

/// Modifier keys as a message found them: alt, ctrl, shift.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Mods {
    pub(crate) alt: bool,
    pub(crate) ctrl: bool,
    pub(crate) shift: bool,
}

/// At most this many messages wait (the presenting thread may stall).
const MOST: usize = 1024;

/// `WM_MOUSELEAVE` (in the system's headers with the tracking calls).
const MOUSE_LEAVE: u32 = 0x02A3;

static QUEUE: Mutex<Vec<(Raw, Mods)>> = Mutex::new(Vec::new());
/// The window messages come from.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// A message has come through [`message`]: the keys are taken there.
static SEEN: AtomicBool = AtomicBool::new(false);
/// A high surrogate waiting for its low half.
static HIGH: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
/// The cursor egui asks for ([`Cursor`]).
static CURSOR: AtomicU8 = AtomicU8::new(0);

/// The cursors the menu shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Cursor {
    Arrow = 0,
    Text = 1,
    Hand = 2,
    SizeWe = 3,
    SizeNs = 4,
    SizeAll = 5,
}

pub(crate) fn set_cursor(cursor: Cursor) {
    CURSOR.store(cursor as u8, Relaxed);
}

fn cursor_id() -> windows_sys::core::PCWSTR {
    match CURSOR.load(Relaxed) {
        1 => IDC_IBEAM,
        2 => IDC_HAND,
        3 => IDC_SIZEWE,
        4 => IDC_SIZENS,
        5 => IDC_SIZEALL,
        _ => IDC_ARROW,
    }
}

fn push(raw: Raw, mods: Mods) {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if queue.len() < MOST {
        queue.push((raw, mods));
    }
}

/// The messages since the last call.
pub(crate) fn take() -> Vec<(Raw, Mods)> {
    std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()))
}

fn mods() -> Mods {
    // SAFETY: plain queries of this thread's key state.
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(vk)) } < 0;
    Mods {
        alt: down(VK_MENU),
        ctrl: down(VK_CONTROL),
        shift: down(VK_SHIFT),
    }
}

/// A point of the client area as shares of it.
fn share(hwnd: HWND, x: i32, y: i32) -> [f32; 2] {
    let mut rect = RECT::default();
    // SAFETY: a window of this process and room for the answer.
    unsafe { GetClientRect(hwnd, &mut rect) };
    let w = (rect.right - rect.left).max(1) as f32;
    let h = (rect.bottom - rect.top).max(1) as f32;
    [x as f32 / w, y as f32 / h]
}

fn point(lparam: isize) -> (i32, i32) {
    (
        i32::from(lparam as u16 as i16),
        i32::from((lparam >> 16) as u16 as i16),
    )
}

/// What our window procedure does with `msg` before the title's: `Some`
/// with the answer if the title is not to see it. `hwnd` is the window's
/// handle as an integer.
pub fn message(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
    if !super::enabled() {
        return None;
    }
    let window = hwnd as HWND;
    WINDOW.store(hwnd, Relaxed);
    SEEN.store(true, Relaxed);
    let key_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
    let key_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
    if key_down || key_up {
        let vk = wparam as u16;
        let repeat = lparam & (1 << 30) != 0;
        // The F11 mod menu's key, and its own keys while it shows (ported
        // from larp's mod menu, 2026-12-11, the user's request to bring the
        // Larp+ menus to this engine): `super::modmenu::key`.
        if super::modmenu::key(vk, key_down, repeat) {
            return Some(0);
        }
        // The shared hotkey table (`mudskipper_menu::keys`, plan UI-9,
        // 2026-12-07): each key acts with exactly its modifiers, as in larp.
        // F1 and F10 the menu; F3 and F9 the HUD; F5 the specs; F2 the
        // recording and F4 its mark (Alt+F4 stays the window's); F7 the
        // first-person view where its hook is placed; outside the menu `[`
        // saves every frame generation debug view of the next in-between
        // frame (`crate::interp::shoot`) and `]` runs or stops the timed
        // test (`super::script`). Shift+F9 is the indirect-light stand-in's
        // reset while its keys are on (`crate::ambient` reads it), else the
        // HUD's as F9. F6, Shift+F6 and F8 are the stand-in's alone.
        // Since 2026-12-11 (the user's request to bring larp's F1 to F11 keys
        // and panels to the Mudskipper AMD build): F3 and F9 go through the
        // performance panel's sizes as larp's F9 (small, full, off); F8 goes
        // through the vehicle camera's centring where its hook is placed
        // (`crate::playkeys`, larp's F8), the stand-in's creases then stay
        // with the F1 Lighting tab; F6 frees or locks the mouse where the
        // PC-style keys are on (`mudskipper_hle`'s gameinput reads it, the
        // title still gets it as before).
        use mudskipper_menu::keys::Action;
        let act = u8::try_from(vk).ok().and_then(|key| mudskipper_menu::keys::action(key, &held_modifiers()));
        let now = key_down && !repeat;
        // Acts on the press (not its repeats) and takes the key from the title.
        let run = |act: fn()| {
            if now {
                act();
            }
            true
        };
        let taken = match act {
            Some(Action::Menu) => run(|| super::set_menu(!super::captured())),
            Some(Action::Panel) => run(super::cycle_hud),
            Some(Action::ResetLighting) if !crate::ambient::keys_taken() => run(super::cycle_hud),
            Some(Action::Specs) => run(super::toggle_specs),
            Some(Action::Recording) => run(super::record::toggle),
            Some(Action::Mark) => run(super::record::mark),
            Some(Action::FirstPerson) if crate::firstperson::available() => run(crate::firstperson::key),
            // F8: the vehicle camera's centring (2026-12-11, larp's F8).
            Some(Action::Crease) if !super::captured() && crate::playkeys::f8_is_camera() => run(crate::playkeys::cycle_camera),
            // `MUD_TEST_KEYS=0` gives `[` back to the title (2026-12-07, plan UI-9).
        Some(Action::TestKey) if !super::captured() && test_keys() => run(crate::interp::shoot),
            Some(Action::TimedTest) if !super::captured() => run(super::script::press),
            _ => false,
        };
        if taken {
            return Some(0);
        }
        if !super::captured() {
            return None;
        }
        // Esc closes the menu, unless the F1 menu takes it as its own back
        // (from a page's rows to the page list, out of a value's list or the
        // reset question; larp's back, 2026-12-11, the user's request to
        // bring larp's F1 to this engine): it goes to the menu as a key then.
        if key_down && vk == VK_ESCAPE && !super::ui::wants_keyboard() && !super::shared_menu::takes_back() {
            super::set_menu(false);
            return Some(0);
        }
        // A key of the keyboard: the F1 menu's foot shows the keys again, as
        // larp's does (2026-12-11, the user's (words left out) request).
        if key_down {
            super::shared_menu::from_pad(false);
        }
        push(
            Raw::Key {
                vk,
                pressed: key_down,
                repeat,
            },
            mods(),
        );
        return Some(0);
    }
    if !super::captured() {
        return None;
    }
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            push(Raw::Moved(share(window, x, y)), mods());
            Some(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK => {
            let (x, y) = point(lparam);
            let button = match msg {
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => 0,
                WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK => 1,
                _ => 2,
            };
            let pressed = !matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP);
            // SAFETY: our own window, on its thread.
            unsafe {
                if pressed {
                    SetCapture(window);
                } else {
                    ReleaseCapture();
                }
            }
            // A click: the F1 menu's foot shows the keys, not the pad's
            // buttons (2026-12-11, larp's, the user's (words left out) request).
            if pressed {
                super::shared_menu::from_pad(false);
            }
            push(
                Raw::Button {
                    at: share(window, x, y),
                    button,
                    pressed,
                },
                mods(),
            );
            Some(0)
        }
        WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK => Some(1),
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let notches = f32::from((wparam >> 16) as u16 as i16) / 120.0;
            let delta = if msg == WM_MOUSEWHEEL {
                [0.0, notches]
            } else {
                [-notches, 0.0]
            };
            push(Raw::Wheel(delta), mods());
            Some(0)
        }
        MOUSE_LEAVE => {
            push(Raw::Gone, Mods::default());
            Some(0)
        }
        WM_CHAR => {
            let unit = wparam as u16;
            if (0xD800..0xDC00).contains(&unit) {
                HIGH.store(unit, Relaxed);
                return Some(0);
            }
            let units = match HIGH.swap(0, Relaxed) {
                0 => vec![unit],
                high => vec![high, unit],
            };
            let text: String = char::decode_utf16(units)
                .filter_map(Result::ok)
                .filter(|c| !c.is_control())
                .collect();
            if !text.is_empty() {
                push(Raw::Text(text), mods());
            }
            Some(0)
        }
        WM_SYSCHAR | WM_DEADCHAR | WM_SYSDEADCHAR | WM_UNICHAR | WM_HOTKEY | WM_APPCOMMAND => {
            Some(0)
        }
        // Raw input must still be let go of by the system.
        // SAFETY: the window's own message, answered as the system would.
        WM_INPUT => Some(unsafe { DefWindowProcW(window, msg, wparam, lparam) }),
        WM_SETCURSOR if lparam as u32 & 0xFFFF == HTCLIENT => {
            // SAFETY: a system cursor, set on the window's thread.
            unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), cursor_id())) };
            Some(1)
        }
        _ => None,
    }
}

/// The menu opened or closed: what was queued goes, and the window is asked
/// to set its cursor again at once (shown with the menu; the title's or
/// none after).
pub(crate) fn menu_changed(open: bool) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    HIGH.store(0, Relaxed);
    // The F1 menu opens in its page list, every group closed, as larp's
    // (2026-12-11, the user's request to bring larp's F1 to this engine).
    if open {
        super::shared_menu::opened();
    }
    if !open {
        set_cursor(Cursor::Arrow);
    }
    let hwnd = WINDOW.load(Relaxed) as HWND;
    if !hwnd.is_null() {
        let lparam = (HTCLIENT as isize) | ((WM_MOUSEMOVE as isize) << 16);
        // SAFETY: an asynchronous post to a window of this process.
        unsafe { PostMessageW(hwnd, WM_SETCURSOR, hwnd as usize, lparam) };
        if !open {
            // SAFETY: as above; a held capture is let go.
            unsafe { ReleaseCapture() };
        }
    }
}

/// The presenting thread's look at the keys while no message came through
/// [`message`] (no window procedure of ours in front of the title's): F1,
/// F3, Esc, F2, F4, `[`, `]`, F5, F7, F9 and (2026-12-11, larp's F8, where
/// the vehicle camera's hook is placed) F8, and with the menu open the
/// arrows, Enter, the cursor and the left button.
pub(crate) fn poll() {
    static DOWN: [AtomicBool; 17] = [const { AtomicBool::new(false) }; 17];
    static AT: Mutex<Option<(i32, i32)>> = Mutex::new(None);
    if SEEN.load(Relaxed) || !super::enabled() {
        return;
    }
    let foreground = foreground();
    let Some(hwnd) = foreground else {
        return;
    };
    // The F11 mod menu's keys here too; while its panel shows they are its
    // own (2026-12-11, the port of larp's mod menu): the keys below are
    // still followed, so a key it took (F1 over it) is not taken again here.
    let taken = super::modmenu::poll();
    for (i, vk) in [
        VK_F1, VK_F3, VK_ESCAPE, VK_LBUTTON, VK_F2, VK_F4, VK_OEM_4, VK_OEM_6, VK_F5, VK_F7, VK_F9,
        VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_F8,
    ]
    .into_iter()
    .enumerate()
    {
        // SAFETY: a plain query.
        let down = unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
        if DOWN[i].swap(down, Relaxed) == down || taken {
            continue;
        }
        match (i, down) {
            (0, true) => super::set_menu(!super::captured()),
            // (F3 and F9 the panel's sizes since 2026-12-11, larp's F9.)
            (1, true) => super::cycle_hud(),
            (4, true) => super::record::toggle(),
            // (Not with Alt: Alt+F4 is the window's.)
            // SAFETY: a plain query.
            (5, true) if unsafe { GetAsyncKeyState(i32::from(VK_MENU)) } >= 0 => {
                super::record::mark()
            }
            // Esc as the F1 menu's own back while it takes it (2026-12-11,
            // larp's back), else it closes the menu.
            (2, true) if super::captured() && super::shared_menu::takes_back() => {
                push(Raw::Key { vk, pressed: true, repeat: false }, mods_async());
                push(Raw::Key { vk, pressed: false, repeat: false }, mods_async());
            }
            (2, true) if super::captured() => super::set_menu(false),
            (6, true) if !super::captured() => crate::interp::shoot(),
            (7, true) if !super::captured() => super::script::press(),
            (8, true) => super::toggle_specs(),
            (9, true) => crate::firstperson::key(),
            (10, true) if !(crate::ambient::keys_taken() && shift_down()) => super::cycle_hud(),
            // F8 alone: the vehicle camera's centring (2026-12-11, larp's F8).
            (16, true) if !super::captured() && crate::playkeys::f8_is_camera() && !any_modifier_async() => {
                crate::playkeys::cycle_camera()
            }
            // The menu's rows by keys (`super::ui` navigation).
            (11..=15, _) if super::captured() => push(
                Raw::Key {
                    vk,
                    pressed: down,
                    repeat: false,
                },
                mods_async(),
            ),
            (3, _) if super::captured() => {
                let at = cursor_share(hwnd);
                push(
                    Raw::Button {
                        at,
                        button: 0,
                        pressed: down,
                    },
                    mods_async(),
                );
            }
            _ => {}
        }
    }
    if super::captured() && !taken {
        let mut pos = POINT::default();
        // SAFETY: room for the answer.
        if unsafe { GetCursorPos(&mut pos) } != 0 {
            let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
            if *at != Some((pos.x, pos.y)) {
                *at = Some((pos.x, pos.y));
                push(Raw::Moved(cursor_share(hwnd)), mods_async());
            }
        }
    }
}

/// Whether `[` saves the frame generation's debug views (`crate::interp`):
/// on, as it always was, unless `MUD_TEST_KEYS=0` (2026-12-07, plan UI-9;
/// larp has no such key, its `]` is behind `LARP_TIMED_TEST`).
fn test_keys() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_TEST_KEYS").map_or(true, |v| v.trim() != "0"))
}

/// Whether Shift is held now.
/// The modifiers held now, as the shared hotkey table takes them
/// (2026-12-07, plan UI-9).
fn held_modifiers() -> Vec<u8> {
    use mudskipper_menu::keys::vk;
    // SAFETY: plain queries.
    [vk::SHIFT, vk::CONTROL, vk::ALT].into_iter().filter(|&k| unsafe { GetKeyState(i32::from(k)) } < 0).collect()
}

fn shift_down() -> bool {
    // SAFETY: a plain query.
    unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) < 0 }
}

/// Whether Shift, Ctrl or Alt is held now (for [`poll`]'s F8, 2026-12-11:
/// the shared table's keys act with exactly their modifiers).
fn any_modifier_async() -> bool {
    // SAFETY: plain queries.
    [VK_SHIFT, VK_CONTROL, VK_MENU].into_iter().any(|k| unsafe { GetAsyncKeyState(i32::from(k)) } < 0)
}

fn mods_async() -> Mods {
    // SAFETY: plain queries.
    let down = |vk: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    Mods {
        alt: down(VK_MENU),
        ctrl: down(VK_CONTROL),
        shift: down(VK_SHIFT),
    }
}

/// The foreground window if it is one of this process's.
fn foreground() -> Option<HWND> {
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    let hwnd = unsafe { GetForegroundWindow() };
    unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
    (process == std::process::id() && !hwnd.is_null()).then_some(hwnd)
}

fn cursor_share(hwnd: HWND) -> [f32; 2] {
    let mut pos = POINT::default();
    // SAFETY: room for the answers; a window of this process.
    unsafe {
        GetCursorPos(&mut pos);
        ScreenToClient(hwnd, &mut pos);
    }
    share(hwnd, pos.x, pos.y)
}

/// egui's name of a virtual key, for those the menu uses.
pub(crate) fn key(vk: u16) -> Option<egui::Key> {
    use egui::Key as K;
    const LETTERS: [K; 26] = [
        K::A,
        K::B,
        K::C,
        K::D,
        K::E,
        K::F,
        K::G,
        K::H,
        K::I,
        K::J,
        K::K,
        K::L,
        K::M,
        K::N,
        K::O,
        K::P,
        K::Q,
        K::R,
        K::S,
        K::T,
        K::U,
        K::V,
        K::W,
        K::X,
        K::Y,
        K::Z,
    ];
    const DIGITS: [K; 10] = [
        K::Num0,
        K::Num1,
        K::Num2,
        K::Num3,
        K::Num4,
        K::Num5,
        K::Num6,
        K::Num7,
        K::Num8,
        K::Num9,
    ];
    Some(match vk {
        VK_LEFT => K::ArrowLeft,
        VK_RIGHT => K::ArrowRight,
        VK_UP => K::ArrowUp,
        VK_DOWN => K::ArrowDown,
        VK_ESCAPE => K::Escape,
        VK_TAB => K::Tab,
        VK_BACK => K::Backspace,
        VK_RETURN => K::Enter,
        VK_SPACE => K::Space,
        VK_INSERT => K::Insert,
        VK_DELETE => K::Delete,
        VK_HOME => K::Home,
        VK_END => K::End,
        VK_PRIOR => K::PageUp,
        VK_NEXT => K::PageDown,
        VK_OEM_MINUS | VK_SUBTRACT => K::Minus,
        VK_OEM_PLUS | VK_ADD => K::Plus,
        VK_OEM_PERIOD | VK_DECIMAL => K::Period,
        VK_OEM_COMMA => K::Comma,
        0x30..=0x39 => DIGITS[usize::from(vk - 0x30)],
        0x60..=0x69 => DIGITS[usize::from(vk - 0x60)],
        0x41..=0x5A => LETTERS[usize::from(vk - 0x41)],
        _ => return None,
    })
}

/// The pads' buttons (the title's bits, `mudskipper_hle` gameinput), every
/// poll of the pads: View + Menu, or LB + RB + View, opens and closes the
/// menu (as on the NVIDIA engine); while it is open the D-pad moves and
/// steps (held: repeats), A changes, B goes back, LB / RB change tabs.
/// The title reads the pads at rest while the menu is open.
pub fn pad(buttons: u32) {
    const MENU: u32 = 0x1;
    const VIEW: u32 = 0x2;
    const A: u32 = 0x4;
    const B: u32 = 0x8;
    const UP: u32 = 0x40;
    const DOWN: u32 = 0x80;
    const LEFT: u32 = 0x100;
    const RIGHT: u32 = 0x200;
    const LB: u32 = 0x400;
    const RB: u32 = 0x800;
    const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
    /// A direction held repeats after this, then this often (ms).
    const REPEAT_AFTER: u64 = 350;
    const REPEAT_EVERY: u64 = 90;
    static HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static NEXT_REPEAT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !super::enabled() {
        return;
    }
    // The F11 mod menu's pad chord (RB and the d-pad's left by default), and
    // its buttons while its panel shows (2026-12-11, the port of larp's mod
    // menu): `super::modmenu::pad`. What was held is kept for the menu's keys.
    if super::modmenu::pad(buttons) {
        HELD.store(buttons, Relaxed);
        return;
    }
    let before = HELD.swap(buttons, Relaxed);
    let pressed = buttons & !before;
    let chord = |c: u32| buttons & c == c && pressed & c != 0;
    if chord(VIEW | MENU) || chord(LB | RB | VIEW) {
        super::set_menu(!super::captured());
        return;
    }
    if !super::captured() {
        return;
    }
    // A button of the pad: the F1 menu's foot shows the pad's buttons, as
    // larp's does once its pad is used (2026-12-11, the user's (words left out)).
    if pressed != 0 {
        super::shared_menu::from_pad(true);
    }
    let tap = |vk: u16, repeat: bool| {
        push(Raw::Key { vk, pressed: true, repeat }, Mods::default());
        push(Raw::Key { vk, pressed: false, repeat: false }, Mods::default());
    };
    let now = crate::host::now_ms();
    let direction = |bit: u32| match bit {
        UP => VK_UP,
        DOWN => VK_DOWN,
        LEFT => VK_LEFT,
        _ => VK_RIGHT,
    };
    for bit in [UP, DOWN, LEFT, RIGHT] {
        if pressed & bit != 0 {
            tap(direction(bit), false);
            NEXT_REPEAT.store(now + REPEAT_AFTER, Relaxed);
        }
    }
    let held = buttons & DIRECTIONS & before;
    if held != 0 && pressed & DIRECTIONS == 0 && now >= NEXT_REPEAT.load(Relaxed) {
        NEXT_REPEAT.store(now + REPEAT_EVERY, Relaxed);
        // One direction repeats: the first of those held.
        if let Some(bit) = [UP, DOWN, LEFT, RIGHT].into_iter().find(|b| held & b != 0) {
            tap(direction(bit), true);
        }
    }
    if pressed & A != 0 {
        tap(VK_RETURN, false);
    }
    // B: the F1 menu's own back while it takes it (larp's: rows, then the
    // page list, then closed; 2026-12-11, the user's request to bring
    // larp's F1 to this engine), else it closes the menu as before.
    if pressed & B != 0 && super::shared_menu::takes_back() {
        tap(VK_ESCAPE, false);
    } else if pressed & B != 0 && !super::ui::wants_keyboard() {
        super::set_menu(false);
    }
    // X resets the picked row and Y asks to reset the page, as on larp's F1
    // (Space and F there; 2026-12-11). The egui menu (`MUD_MENU=old`) gets
    // neither, as before.
    if super::shared_menu::asked() {
        const X: u32 = 0x10;
        const Y: u32 = 0x20;
        if pressed & X != 0 {
            tap(VK_SPACE, false);
        }
        if pressed & Y != 0 {
            tap(u16::from(b'F'), false);
        }
    }
    if pressed & LB != 0 {
        tap(u16::from(b'Q'), false);
    }
    if pressed & RB != 0 {
        tap(u16::from(b'E'), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_by_name() {
        assert_eq!(key(VK_RETURN), Some(egui::Key::Enter));
        assert_eq!(key(0x41), Some(egui::Key::A));
        assert_eq!(key(0x5A), Some(egui::Key::Z));
        assert_eq!(key(0x39), Some(egui::Key::Num9));
        assert_eq!(key(0x65), Some(egui::Key::Num5));
        assert_eq!(key(VK_F11), None);
    }

    #[test]
    fn points_are_signed() {
        assert_eq!(point(((-5i32 as u16 as isize) << 16) | 12), (12, -5));
    }
}
