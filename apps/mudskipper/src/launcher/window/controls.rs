//! 2026-12-17. Use the actual hit map so arrows and gamepads follow the
//! layout in every language and scale. Read only the foreground window.
use super::super::comfort;
use super::*;
use mudskipper_menu::keys::bind::pad;
use std::cell::{Cell, RefCell};

pub(super) const POLL: usize = 7;

thread_local! {
    static FOCUS: Cell<Option<Hit>> = const { Cell::new(None) };
    static LAST: Cell<(u32,u64)> = const { Cell::new((0,0)) };
    static SCAN: Cell<u64> = const { Cell::new(0) };
    /// The open list the keys are in ([`in_list`]): which one, and where
    /// the keyboard is in it with what is being typed.
    static LIST: RefCell<Option<(u8, comfort::List)>> = const { RefCell::new(None) };
    /// The space has just pressed something ([`typed`]).
    static SPACE: Cell<bool> = const { Cell::new(false) };
}

// 2026-12-22. An open list by keyboard: in the Play settings menu, Up and Down move a row and stop at the ends, Home and End
// go to the first and the last, Enter and the space choose the row that is lit, and a letter goes to the next row that starts
// with it (more letters typed quickly go on with the word). Esc closes the list as before (`window::procedure`,
// `settings::keys`). Before, the arrows went by the places of the regions, Home, End and letters did nothing, and a letter
// that is a key of the window's (Q, E, H) did its own work under the open list.

/// A setting's open drop-down ([`open_list`]).
const DROP: u8 = 1;

/// The list that is open: which (0 the Play settings menu, [`DROP`] a
/// setting's values) and its rows from the top, each with what a
/// press on it is and its name. A row that cannot be pressed now is not among them.
fn open_list() -> Option<(u8, Vec<(Hit, String)>)> {
    if hub::modal() {
        return None;
    }
    if drop_down::is_open() {
        return Some((DROP, drop_down::rows()));
    }
    play_menu::is_open().then(|| (0, play_menu::rows()))
}

/// What a key did in an open list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The keys' focus goes to this row.
    Light(usize),
    /// This row is pressed.
    Choose(usize),
    /// The key is the list's, and changes nothing.
    Nothing,
}

/// `key` in the open list of `names`, the keys' focus on its row `lit` (none
/// where it is on no row yet: the list was opened with the mouse). With no
/// row lit, Down and Home light the first, Up and End the last, a letter the
/// first row that starts with it, and nothing is chosen: Enter never presses
/// a row the player has not seen lit. Esc is not the list's here.
fn step(list: &mut comfort::List, lit: Option<usize>, key: comfort::Key, names: &[&str], now: std::time::Instant) -> Step {
    use comfort::{Did, Key};
    let Some(last) = names.len().checked_sub(1) else { return Step::Nothing };
    let Some(lit) = lit.filter(|&n| n <= last) else {
        return match key {
            Key::Down | Key::Home => Step::Light(0),
            Key::Up | Key::End => Step::Light(last),
            Key::Letter(letter) if letter != ' ' => {
                // (From the last row on: the first that starts with it.)
                *list = comfort::List::open(last);
                let wanted: String = letter.to_lowercase().collect();
                match list.press(key, names, now) {
                    Did::Lit(n) if names[n].to_lowercase().starts_with(&wanted) => Step::Light(n),
                    _ => Step::Nothing,
                }
            }
            _ => Step::Nothing,
        };
    };
    // (The focus moved by the mouse or a controller meanwhile: from there.)
    if list.lit() != lit {
        *list = comfort::List::open(lit);
    }
    if key == Key::Escape {
        return Step::Nothing;
    }
    match list.press(key, names, now) {
        Did::Lit(n) => Step::Light(n),
        Did::Chose(n) => Step::Choose(n),
        Did::Closed => Step::Nothing,
    }
}

/// `key` (a virtual key of `WM_KEYDOWN`, or a character of `WM_CHAR`) where
/// a list is open: `true` where the key was the list's. A letter's, a
/// digit's or the space's `WM_KEYDOWN` is taken and does nothing, so that
/// no key of the window's works under an open list; its `WM_CHAR` is what
/// is typed.
fn in_list(window: HWND, key: usize, typed: bool) -> bool {
    use comfort::Key;
    let Some((which, rows)) = open_list() else {
        LIST.set(None);
        return false;
    };
    let key = if typed {
        match char::from_u32(key as u32) {
            Some(c) if c == ' ' || c.is_alphanumeric() => Key::Letter(c),
            _ => return false,
        }
    } else {
        match key {
            0x26 => Key::Up,
            0x28 => Key::Down,
            0x24 => Key::Home,
            0x23 => Key::End,
            13 => Key::Enter,
            // (A page of a list that is longer than its room.)
            0x21 | 0x22 if which == DROP => {
                if let Some(n) = drop_down::page(key == 0x22) {
                    FOCUS.set(Some(rows[n].0));
                    drop_down::light(window, n);
                }
                again(window);
                return true;
            }
            // (Left and right have nowhere to go in a list; the letters,
            // digits and the space come as `WM_CHAR`.)
            0x25 | 0x27 | 32 | 0x30..=0x5a => return true,
            _ => return false,
        }
    };
    let names: Vec<&str> = rows.iter().map(|(_, name)| name.as_str()).collect();
    // (A drop-down always has a line lit: the one tried on, by the mouse or the keys.)
    let lit = if which == DROP { drop_down::tried() } else { FOCUS.get().and_then(|hit| rows.iter().position(|(row, _)| *row == hit)) };
    let did = LIST.with_borrow_mut(|list| {
        if list.as_ref().is_none_or(|(of, _)| *of != which) {
            *list = Some((which, comfort::List::open(lit.unwrap_or(0))));
        }
        list.as_mut().map_or(Step::Nothing, |(_, list)| step(list, lit, key, &names, std::time::Instant::now()))
    });
    match did {
        Step::Light(n) => {
            FOCUS.set(Some(rows[n].0));
            if which == DROP {
                drop_down::light(window, n);
            }
        }
        // (Its line may be scrolled out of sight, with no region to press.)
        Step::Choose(n) if which == DROP => drop_down::choose(window, n),
        Step::Choose(n) => {
            let hit = rows[n].0;
            let region = kit_tables().regions().iter().find(|r| r.hit == hit).copied();
            if let Some(region) = region {
                clicked(window, hit, centre(region.at).1, false);
            }
        }
        Step::Nothing => {}
    }
    again(window);
    true
}

/// `WM_CHAR`: a letter, a digit or the space typed where a list is open
/// (2026-12-22); `true` where it was the list's.
pub(super) fn typed(window: HWND, character: usize) -> bool {
    // (The character of the space that has just opened a list: it chooses nothing in it.)
    if SPACE.take() && character == 32 {
        return true;
    }
    in_list(window, character, true)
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
    // (Round where the control is, 2026-12-29.)
    if let Some((at, r)) = FOCUS.get().and_then(|hit| ui.region(hit)) {
        ui.c.stroke_round_argb(at, r, 2., 0xff87efff)
    }
}

fn allowed(hit: Hit) -> bool {
    if ask::modal() {
        matches!(hit, Hit::Own(Own::Answer(_)))
    } else {
        !matches!(hit, Hit::Own(Own::Thumb(_) | Own::Answer(_)))
    }
}

fn centre([x, y, w, h]: Rect) -> (i32, i32) {
    (x + w / 2, y + h / 2)
}

/// The place `key` leads to from `current` among `items`. From nowhere, on
/// Home (`home`), it is what stands in PLAY's place (2026-12-30).
fn next(items: &[kit::Region], current: Option<Hit>, key: usize, home: bool) -> Option<Hit> {
    let source = items
        .iter()
        .find(|r| Some(r.hit) == current && allowed(r.hit));
    let mut choices = items.iter().filter(|r| allowed(r.hit));
    let Some(source) = source else {
        let play = |r: &&kit::Region| matches!(r.hit, Hit::Own(Own::Play | Own::PlayNow | Own::Hub(hub::Action::Go(_))));
        if home && let Some(play) = choices.clone().find(play) {
            return Some(play.hit);
        }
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

/// Whether a key message is Enter or the space repeating because it is held down (bit 30 of
/// `l`): one press is one press, wherever the focus goes with it. The arrows repeat.
pub(super) fn held(key: WPARAM, l: LPARAM) -> bool {
    matches!(key, 13 | 32) && l & (1 << 30) != 0
}

pub(super) fn key(window: HWND, key: usize) -> bool {
    // (The achievements' tiles are gone over also where they are scrolled out of sight.)
    if !hub::modal() && !play_menu::is_open() && with(|s| s.page == Page::Achievements).unwrap_or(false) && page_achievements::key(key) {
        again(window);
        return true;
    }
    // (An open list's keys are its own, 2026-12-22.)
    if in_list(window, key, false) {
        return true;
    }
    match key {
        0x25..=0x28 => {
            // (In a box the arrows start from the answer Enter takes, 2026-12-22.)
            let home = with(|s| s.page == Page::Home).unwrap_or(false);
            let to = next(kit_tables().regions(), FOCUS.get().or_else(ask::enters), key, home);
            if let Some(to) = to {
                FOCUS.set(Some(to))
            }
        }
        0x21 | 0x22 => {
            let (x, y) = centre(page_area(with(|s| s.page).unwrap_or(Page::Home)));
            kit_tables().wheel(x, y, if key == 0x21 { -180 } else { 180 }, now_ms());
            clear();
        }
        13 | 32 => {
            let Some(hit) = FOCUS.get() else { return false };
            SPACE.set(key == 32);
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

/// An XInput pad's buttons (`XINPUT_GAMEPAD`'s `wButtons`) as the engine numbers them.
fn xinput_held(buttons: u32) -> u32 {
    const HAS: [(u32, u32); 14] = [
        (0x1, pad::UP),
        (0x2, pad::DOWN),
        (0x4, pad::LEFT),
        (0x8, pad::RIGHT),
        (0x10, pad::MENU),
        (0x20, pad::VIEW),
        (0x40, pad::L3),
        (0x80, pad::R3),
        (0x100, pad::LB),
        (0x200, pad::RB),
        (0x1000, pad::A),
        (0x2000, pad::B),
        (0x4000, pad::X),
        (0x8000, pad::Y),
    ];
    HAS.iter().filter(|(bit, _)| buttons & bit != 0).fold(0, |all, (_, button)| all | button)
}

/// A PlayStation pad's, from Windows' own game controllers: `buttons` in the pad's order (square,
/// cross, circle, triangle, L1, R1, L2, R2, Create, Options, L3, R3) and its d-pad's angle in
/// hundredths of a degree, 65535 where it is let go.
fn playstation_held(buttons: u32, angle: u32) -> u32 {
    const HAS: [(u32, u32); 10] = [
        (0x1, pad::X),
        (0x2, pad::A),
        (0x4, pad::B),
        (0x8, pad::Y),
        (0x10, pad::LB),
        (0x20, pad::RB),
        (0x100, pad::VIEW),
        (0x200, pad::MENU),
        (0x400, pad::L3),
        (0x800, pad::R3),
    ];
    let way = match angle {
        0 => pad::UP,
        4500 => pad::UP | pad::RIGHT,
        9000 => pad::RIGHT,
        13500 => pad::RIGHT | pad::DOWN,
        18000 => pad::DOWN,
        22500 => pad::DOWN | pad::LEFT,
        27000 => pad::LEFT,
        31500 => pad::LEFT | pad::UP,
        _ => 0,
    };
    HAS.iter().filter(|(bit, _)| buttons & bit != 0).fold(way, |all, (_, button)| all | button)
}

/// The buttons held on the first controller there is, for the Info page (2026-12-30): each of
/// them, where [`buttons`] has what the launcher is steered with.
fn held_buttons() -> Option<u32> {
    let mut state = [0u32; 4];
    let mut joy = [0u32; 13];
    (joy[0], joy[1]) = (52, 0xc3);
    // SAFETY: as in `buttons`.
    unsafe {
        (0..4)
            .find_map(|slot| (XInputGetState(slot, &mut state) == 0).then(|| xinput_held(state[1] & 0xffff)))
            .or_else(|| (0..4).find_map(|slot| (joyGetPosEx(slot, &mut joy) == 0).then(|| playstation_held(joy[8], joy[10]))))
    }
}

pub(super) fn poll(window: HWND) {
    let now = now_ms();
    // SAFETY: the foreground window is borrowed only for this comparison.
    let front = unsafe { GetForegroundWindow() } == window;
    // (While the Info page waits for a key or for buttons, the controller moves nothing; also not
    // with what is still held when the wait is over.)
    if front && new_key(window) {
        // (Asked every time only where buttons are waited for: with no controller there, asking
        // takes long.)
        let held = if page_info::waits_for_buttons() || now >= SCAN.get() { held_buttons() } else { None };
        if page_info::held(held) {
            again(window);
        }
        if held.is_some() {
            LAST.set((buttons().unwrap_or(0), now + 420));
        } else if now >= SCAN.get() {
            SCAN.set(now + 1200);
            LAST.set((0, 0));
        }
        return;
    }
    if PLAYING.load(Ordering::Relaxed) || now < SCAN.get() || !front {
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
        // (The shoulder buttons are Q and E, which a box's line would take as
        // letters: 2026-12-22. An open drop-down too.)
        if changed & flag != 0 && !((ask::modal() || drop_down::is_open()) && matches!(vk, 0x51 | 0x45)) {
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
    fn enter_and_the_space_do_not_repeat_and_the_arrows_do() {
        for key in [13, 32] {
            assert!(held(key, 1 << 30 | 1), "{key}");
            assert!(!held(key, 1), "{key}: the press itself");
        }
        for key in 0x21..=0x28 {
            assert!(!held(key, 1 << 30 | 1), "{key:#x}");
        }
    }

    /// Both kinds of controller give the same buttons for the same place under the thumb.
    #[test]
    fn a_controllers_buttons_are_the_engines() {
        assert_eq!(xinput_held(0x10 | 0x20), pad::VIEW | pad::MENU);
        assert_eq!(xinput_held(0x100 | 0x200 | 0x4 | 0x80), pad::LB | pad::RB | pad::LEFT | pad::R3);
        assert_eq!(xinput_held(0xf000), pad::A | pad::B | pad::X | pad::Y);
        assert_eq!(xinput_held(0xffff).count_ones(), 14);
        assert_eq!(playstation_held(0x300, 65535), pad::VIEW | pad::MENU);
        assert_eq!(playstation_held(0x20, 27000), pad::RB | pad::LEFT);
        assert_eq!(playstation_held(0x100 | 0x800, 65535), pad::VIEW | pad::R3);
        assert_eq!(playstation_held(0xf, 4500), pad::A | pad::B | pad::X | pad::Y | pad::UP | pad::RIGHT);
        // The triggers and the PlayStation button are none.
        assert_eq!(playstation_held(0x40 | 0x80 | 0x1000 | 0x2000, 65535), 0);
    }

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
        assert_eq!(next(&row, Some(Hit::Page(0)), 0x27, false), Some(Hit::Page(1)));
        assert_eq!(next(&row, Some(Hit::Page(0)), 0x28, false), Some(Hit::Page(2)));
        assert_eq!(next(&row, Some(Hit::Page(0)), 0x25, false), None);
    }

    /// PLAY is the first place the arrows (and a controller) come to on Home, and the
    /// arrow at its right end the next to the right; on the other pages it is a tab, as
    /// before.
    #[test]
    fn play_is_the_first_place_on_home() {
        let region = |hit, at| kit::Region { hit: Hit::Own(hit), at };
        let all = [region(Own::Nav(Page::Home), [230, 8, 90, 36]), region(Own::Play, [400, 440, 262, 64]), region(Own::PlaySettings, [662, 440, 58, 64]), region(Own::Problem, [12, 600, 196, 36])];
        for key in 0x25..=0x28 {
            assert_eq!(next(&all, None, key, true), Some(Hit::Own(Own::Play)), "{key:#x}");
            assert_eq!(next(&all, None, key, false), Some(Hit::Own(Own::Nav(Page::Home))), "{key:#x}");
        }
        assert_eq!(next(&all, Some(Hit::Own(Own::Play)), 0x27, true), Some(Hit::Own(Own::PlaySettings)));
        assert_eq!(next(&all, Some(Hit::Own(Own::PlaySettings)), 0x25, true), Some(Hit::Own(Own::Play)));
    }

    /// An open list by keyboard (2026-12-22): from no row lit, the first key
    /// lights a row and chooses nothing; then the rows are moved through,
    /// found by their first letters and chosen, as `comfort::List` goes.
    #[test]
    fn an_open_list_is_moved_through_by_keyboard() {
        use comfort::{Key, List};
        use std::time::{Duration, Instant};
        let names = ["Prepare and play", "Play now", "Play without mods", "Mods"];
        let now = Instant::now();
        let mut list = List::open(0);
        // Opened with the mouse: no row has the keys yet.
        for (key, to) in [(Key::Down, Step::Light(0)), (Key::Home, Step::Light(0)), (Key::Up, Step::Light(3)), (Key::End, Step::Light(3))] {
            assert_eq!(step(&mut list, None, key, &names, now), to, "{key:?}");
        }
        for key in [Key::Enter, Key::Letter(' '), Key::Escape, Key::Letter('x')] {
            assert_eq!(step(&mut list, None, key, &names, now), Step::Nothing, "{key:?}: nothing chosen blind");
        }
        assert_eq!(step(&mut list, None, Key::Letter('m'), &names, now), Step::Light(3));
        assert_eq!(step(&mut list, None, Key::Letter('P'), &names, now), Step::Light(0));
        // A row is lit: down to the end and no further, Home, End, Enter.
        let mut list = List::open(0);
        assert_eq!(step(&mut list, Some(0), Key::Down, &names, now), Step::Light(1));
        assert_eq!(step(&mut list, Some(1), Key::End, &names, now), Step::Light(3));
        assert_eq!(step(&mut list, Some(3), Key::Down, &names, now), Step::Light(3));
        assert_eq!(step(&mut list, Some(3), Key::Home, &names, now), Step::Light(0));
        assert_eq!(step(&mut list, Some(0), Key::Up, &names, now), Step::Light(0));
        assert_eq!(step(&mut list, Some(0), Key::Enter, &names, now), Step::Choose(0));
        assert_eq!(step(&mut list, Some(0), Key::Letter(' '), &names, now), Step::Choose(0));
        assert_eq!(step(&mut list, Some(0), Key::Escape, &names, now), Step::Nothing, "Esc is the window's");
        // The same letter again: the next row with it, and round.
        let mut list = List::open(0);
        let mut lit = 0;
        for (n, to) in [1, 2, 0].into_iter().enumerate() {
            let Step::Light(row) = step(&mut list, Some(lit), Key::Letter('p'), &names, now + Duration::from_secs(n as u64 * 2)) else { panic!("{n}") };
            assert_eq!(row, to, "{n}");
            lit = row;
        }
        // More letters typed quickly go on with the word.
        let later = now + Duration::from_secs(60);
        let mut lit = 0;
        for (letter, to) in "play w".chars().zip([1, 1, 1, 1, 1, 2]) {
            let Step::Light(row) = step(&mut list, Some(lit), Key::Letter(letter), &names, later) else { panic!("{letter:?}") };
            assert_eq!(row, to, "{letter:?}");
            lit = row;
        }
        // The focus moved by the mouse meanwhile: the keys go on from there.
        assert_eq!(step(&mut list, Some(3), Key::Up, &names, later + Duration::from_secs(5)), Step::Light(2));
        // A row that is gone, and a list with no rows.
        assert_eq!(step(&mut list, Some(9), Key::Down, &names, later), Step::Light(0));
        assert_eq!(step(&mut list, Some(0), Key::Enter, &[], later), Step::Nothing);
    }

    /// The Play settings menu's rows are its four choices, from the top; and
    /// with it closed (and no window, as in a test) no list is open.
    #[test]
    fn the_play_settings_menu_is_a_list_of_its_four_choices() {
        play_menu::set_open(false);
        assert!(open_list().is_none());
        play_menu::set_open(true);
        let found = open_list();
        play_menu::set_open(false);
        let (which, rows) = found.expect("the Play settings menu");
        assert_eq!((which, rows.len()), (0, 4));
        for (n, (hit, name)) in rows.iter().enumerate() {
            assert_eq!(*hit, Hit::Own(Own::PlayChoice(n as u8)));
            assert!(!name.is_empty());
        }
    }
}
