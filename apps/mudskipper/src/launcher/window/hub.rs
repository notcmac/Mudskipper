//! 2026-12-17. Both vendors share the same 1.6 trial shell. Keep dialogs
//! inside the launcher, including errors received from background jobs.
use super::*;
use kit::{Button, INK, LINE, ROSE};
use std::cell::RefCell;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

pub(super) const NOTICE: u32 = WM_APP + 62;
pub(super) const WELCOME: usize = 6;
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FIRST: AtomicBool = AtomicBool::new(false);
static WAITING_FOR_FIX: AtomicBool = AtomicBool::new(false);
const RESTART: u32 = MB_YESNO | MB_DEFBUTTON2;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Action {
    Go(Page),
    Components,
    Library(library::Action),
    Profile(profiles::Action),
    /// 2026-12-19. The Mods page's add-on data packs.
    AddonPacks(addon_packs::Action),
}

pub(super) fn act(window: HWND, action: Action) {
    match action {
        Action::Go(p) => switch_page(window, p),
        Action::Components => super::super::components::open(window),
        Action::Library(a) => library::act(window, a),
        Action::Profile(a) => profiles::act(window, a),
        Action::AddonPacks(a) => addon_packs::act(window, a),
    }
}

// (The theme, kept apart from the engines' F1 data on 2026-12-17, is the
// skin module's since 2026-12-18: `skin.rs`.)
thread_local! {
    static DIALOG: RefCell<Option<Card>> = const { RefCell::new(None) };
}

/// A Yes/No question open, or none, for the pictures.
#[cfg(test)]
pub(super) fn show_for_test(text: Option<&str>) {
    DIALOG.set(text.map(|text| Card {
        text: text.to_owned(),
        buttons: vec![(IDYES, "look.reset.yes"), (IDNO, "look.reset.no")],
        result: None,
        input: None,
    }));
}

/// 2026-12-17. Only real launches create the local first-run marker.
pub(super) fn init(window: HWND, c: &Choices) {
    skin::load();
    if let Result::Ok(root) = home() {
        FIRST.store(!root.join("ready-check-v2.txt").exists(), Ordering::Release);
    }
    // The components' look early (2026-12-20), so a press of Play knows what is missing.
    super::super::addons::look(window, c.maker, false);
    // VISE's kit in place early (2026-12-18), so the Mods page shows it.
    std::thread::spawn(library::vise_ready);
    library::refresh(c);
    addon_packs::refresh(c);
    profiles::refresh();
    // SAFETY: timers belong to this window and expire on destruction.
    unsafe {
        SetTimer(window, controls::POLL, 35, None);
        if FIRST.load(Ordering::Acquire) {
            SetTimer(window, WELCOME, OPEN_DARK_MS + OPEN_FADE_MS, None);
        }
    }
}

pub(super) fn welcome(window: HWND) {
    if modal() || BUSY.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: timer installed in init.
    unsafe {
        KillTimer(window, WELCOME);
    }
    if question(window, t("launcher.hub.welcome"), MB_OK) == IDOK {
        switch_page(window, Page::Checks);
        if let Result::Ok(h) = home() {
            let _ = std::fs::create_dir_all(&h);
            let _ = std::fs::write(h.join("ready-check-v2.txt"), b"seen\n");
        }
    }
}

/// Block only genuine requirements on a new install. Warnings are suggestions.
pub(super) fn required(s: &State) -> Option<Page> {
    if !FIRST.load(Ordering::Acquire) {
        return None;
    }
    let (a, b) = shell::summaries(s);
    if !a.known || a.problems > 0 {
        Some(Page::Checks)
    } else if !b.known || b.problems > 0 {
        Some(Page::Runtimes)
    } else {
        None
    }
}

// 2026-12-17. Arm only after an accepted fix. Ordinary rechecks, the
// startup scan and old status lines must never request a Windows restart.
pub(super) fn watch_fix() {
    WAITING_FOR_FIX.store(true, Ordering::Release);
}

pub(super) fn fix_result(window: HWND) {
    if !WAITING_FOR_FIX.load(Ordering::Acquire) || modal() {
        return;
    }
    let report = super::super::pcchecks::report();
    if report.fixing {
        return;
    }
    WAITING_FOR_FIX.store(false, Ordering::Release);
    let Some(said) = report.said else { return };
    // No "done" box after a fix or an Undo that worked (2026-12-19, the owner:
    // "remove the done screen for every aspect of the launcher"): its line goes to
    // the status bar; a failure still says why in a box.
    if said.ok && !said.text.starts_with(t("launcher.checks.done.restart")) {
        status(window, &said.text);
        return;
    }
    if !said.ok || BUSY.load(Ordering::Acquire) {
        say(window, &said.text);
        return;
    }
    let text = format!("{}\n\n{}", said.text, t("launcher.hub.restart"));
    // Two separate actions. Closing, Enter with no selection, or any
    // work starting in the meantime leaves Windows running.
    if question(window, &text, RESTART) != IDYES
        || !yes(window, t("launcher.hub.restart"))
        || BUSY.load(Ordering::Acquire)
        || PLAYING.load(Ordering::Acquire)
        || super::super::update::installing()
    {
        return;
    }
    if let Err(e) = restart_windows() {
        say(window, &e.to_string());
    }
}

// 2026-12-17. Ask the Windows utility directly. No forced app closure,
// command shell, user-supplied path, silent schedule or elevation.
fn restart_windows() -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 512];
    // SAFETY: size and writable storage agree. An oversized path fails closed.
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if n == 0 || n >= buffer.len() {
        return Err(std::io::Error::last_os_error());
    }
    let system = String::from_utf16_lossy(&buffer[..n]);
    let result = std::process::Command::new(Path::new(&system).join("shutdown.exe"))
        .args(["/r", "/t", "0"])
        .creation_flags(0x0800_0000)
        .status()?;
    if result.success() {
        std::result::Result::Ok(())
    } else {
        Err(std::io::Error::other(result.to_string()))
    }
}

struct Card {
    text: String,
    buttons: Vec<(i32, &'static str)>,
    input: Option<String>,
    result: Option<i32>,
}

pub(super) fn modal() -> bool {
    DIALOG.with_borrow(Option::is_some)
}

pub(super) fn answer(id: i32) {
    DIALOG.with_borrow_mut(|card| {
        if let Some(c) = card {
            c.result = Some(id);
        }
    });
}

pub(super) fn key(window: HWND, msg: u32, key: usize) {
    if msg == WM_CLOSE || (msg == WM_KEYDOWN && key == usize::from(VK_ESCAPE)) {
        answer(IDCANCEL);
    } else if msg == WM_KEYDOWN {
        if controls::key(window, key) {
            return;
        }
        if key == usize::from(VK_RETURN) {
            let id = DIALOG.with_borrow(|d| {
                d.as_ref().and_then(|c| {
                    if c.input.is_some() || c.buttons.len() == 1 {
                        Some(IDOK)
                    } else if c.buttons.iter().any(|&(id, _)| id == IDNO) {
                        Some(IDNO)
                    } else {
                        None
                    }
                })
            });
            if let Some(n) = id {
                answer(n)
            }
        }
    } else if msg == WM_CHAR {
        DIALOG.with_borrow_mut(|card| {
            if let Some(s) = card.as_mut().and_then(|c| c.input.as_mut()) {
                if key == 8 {
                    s.pop();
                } else if let Some(ch) = char::from_u32(key as u32)
                    && !ch.is_control()
                    && s.chars().count() < 32
                {
                    s.push(ch);
                }
            }
        });
        again(window);
    }
}

/// 2026-12-17. Stream unusually long diagnostics in a scroll view. Keep
/// choices, including the safe Cancel, fixed below the scrolling content.
pub(super) fn dialog(ui: &mut Ui) {
    DIALOG.with_borrow(|c| {
        let Some(card) = c else { return };
        let w = (lw() - 80).min(660);
        let room = ui.c.text_height(&card.text, w - 74, 16, 400) + 12;
        let h = (room + 160 + if card.input.is_some() { 60 } else { 0 }).clamp(240, lh() - 86);
        // In the middle of the window both ways (`kit::centred` stands a
        // control at the right of its row: the card stood at the right edge).
        let (x, y) = ((lw() - w) / 2, (lh() - h) / 2);
        ui.sheet([0, 0, lw(), lh()], 0x060412, 0.77);
        ui.c.round_argb([x, y, w, h], 18, 0xff21172f);
        ui.c.stroke_round_argb([x, y, w, h], 18, 1., 0x33ffffff);
        ui.c.image(assets().logo, [x + 23, y + 18, 44, 44]);
        ui.c.heading("MUDSKIPPER", [x + 75, y + 20, w - 100, 40], 19, ROSE, LINE);
        let view = [
            x + 30,
            y + 76,
            w - 52,
            h - 154 - if card.input.is_some() { 60 } else { 0 },
        ];
        let top = ui.scroll_begin("hub.dialog", view);
        ui.c.text(
            &card.text,
            [view[0], top, w - 74, room],
            16,
            400,
            INK,
            DT_WORDBREAK,
        );
        ui.scroll_end(room);
        if let Some(input) = &card.input {
            let box_at = [x + 30, y + h - 130, w - 60, 40];
            ui.c.round_argb(box_at, 7, 0xff160f22);
            ui.c.text(
                &format!("{input}│"),
                [x + 42, y + h - 130, w - 82, 40],
                16,
                500,
                INK,
                LINE,
            );
        }
        let mut bx = x + w - 32;
        for &(id, label) in &card.buttons {
            let b = if matches!(id, IDOK | IDYES) {
                Button::primary(t(label))
            } else {
                Button::secondary(t(label))
            };
            let bw = (ui.button_w(&b) + 12).clamp(105, 175);
            bx -= bw;
            ui.button([bx, y + h - 62, bw, 36], &b, Own::Answer(id));
            bx -= 12;
        }
    });
}

pub(super) fn say(window: HWND, text: &str) {
    // SAFETY: check the owning UI thread before entering a local modal loop.
    if unsafe { GetWindowThreadProcessId(window, null_mut()) != GetCurrentThreadId() } || modal() {
        NOTES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(text.to_owned());
        // SAFETY: only a wakeup, never a pointer across threads.
        unsafe {
            PostMessageW(window, NOTICE, 0, 0);
        }
    } else {
        question(window, text, MB_OK);
    }
}

pub(super) fn notice(window: HWND) {
    if modal() {
        return;
    }
    let text = NOTES.lock().unwrap_or_else(|e| e.into_inner()).pop();
    if let Some(text) = text {
        say(window, &text)
    }
}

pub(super) fn question(window: HWND, text: &str, buttons: u32) -> i32 {
    show(window, text, buttons, None).0
}

pub(super) fn name(window: HWND, label: &str) -> Option<String> {
    name_from(window, label, "")
}

/// As [`name`], with `now` in the box to start from (2026-12-21).
pub(super) fn name_from(window: HWND, label: &str, now: &str) -> Option<String> {
    let (id, s) = show(window, label, MB_OKCANCEL, Some(now.to_owned()));
    s.map(|s| s.trim().to_owned())
        .filter(|s| id == IDOK && !s.is_empty())
}

/// Keep the caller's synchronous confirmation contract. The nested pump
/// owns no State or Tables guard, and nested decisions always fail closed.
fn show(window: HWND, text: &str, buttons: u32, input: Option<String>) -> (i32, Option<String>) {
    if modal() {
        return (IDCANCEL, None);
    }
    let mut actions = vec![];
    if buttons == RESTART {
        actions.push((IDNO, "look.ask_restart.later"));
        actions.push((IDYES, "look.ask_restart.now"));
    } else if matches!(buttons, MB_YESNO | MB_YESNOCANCEL) {
        actions.push((IDYES, "look.reset.yes"));
        actions.push((IDNO, "look.reset.no"));
    } else {
        actions.push((IDOK, "launcher.checks.level.good"));
    }
    if matches!(buttons, MB_YESNOCANCEL | MB_OKCANCEL) {
        actions.push((IDCANCEL, "launcher.recommend.review.cancel"));
    }
    controls::clear();
    DIALOG.set(Some(Card {
        text: text.to_owned(),
        buttons: actions,
        result: None,
        input,
    }));
    kit::scroll_to("hub.dialog", 0);
    again(window);
    // SAFETY: Win32 dispatch on the window thread. Repost quit for the
    // main loop and avoid acting on a destroyed or hidden HWND.
    unsafe {
        SetFocus(window);
        UpdateWindow(window);
        let mut msg = MSG::default();
        while DIALOG.with_borrow(|d| d.as_ref().is_some_and(|c| c.result.is_none()))
            && IsWindow(window) != 0
        {
            let code = GetMessageW(&mut msg, null_mut(), 0, 0);
            if code <= 0 {
                if code == 0 {
                    PostQuitMessage(msg.wParam as i32);
                }
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !NOTES.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            PostMessageW(window, NOTICE, 0, 0);
        }
    }
    controls::clear();
    let result = DIALOG
        .take()
        .map(|c| (c.result.unwrap_or(IDCANCEL), c.input))
        .unwrap_or_default();
    if WAITING_FOR_FIX.load(Ordering::Acquire) {
        // SAFETY: a dialog may have been open when the worker finished.
        unsafe {
            PostMessageW(window, super::REFRESH, 0, 0);
        }
    }
    again(window);
    result
}

/// Before a press of Play starts it (2026-12-20, the owner): a warning when the
/// recommended components are not all in place or Ready Check was never run
/// (Yes opens the page, No plays anyway), and, the first Play of each install or
/// update, that the first run may stutter while it warms up. Whether to go on.
pub(super) fn before_play(window: HWND, maker: Maker) -> bool {
    let Result::Ok(root) = home() else { return true };
    let view = super::super::addons::view();
    let missing: Vec<&str> = view.recommended.iter().filter(|r| r.status != super::super::addons::Status::Verified).map(|r| r.title).collect();
    let checked = root.join("ready-check-v2.txt").exists();
    if (view.known && !missing.is_empty()) || !checked {
        let mut text = String::from("Before you play\n\n");
        if view.known && !missing.is_empty() {
            text.push_str(&format!(
                "These recommended components are not installed: {}. Without them the game may not start, or may run slower.\n\n",
                missing.join(", ")
            ));
        }
        if !checked {
            text.push_str("Ready Check has not been run on this PC yet. It finds the usual causes of crashes and low frame rates and fixes them.\n\n");
        }
        text.push_str("Open Ready Check now? (No plays anyway.)");
        if question(window, &text, MB_YESNO) == IDYES {
            if let Result::Ok(h) = home() {
                let _ = std::fs::create_dir_all(&h);
                let _ = std::fs::write(h.join("ready-check-v2.txt"), b"seen\n");
            }
            switch_page(window, if view.known && !missing.is_empty() { Page::Runtimes } else { Page::Checks });
            super::super::addons::look(window, maker, true);
            return false;
        }
    }
    // Once per install or update: the launcher's own build, by its file's time.
    let stamp = std::env::current_exe()
        .ok()
        .and_then(|exe| std::fs::metadata(exe).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mark = root.join("first-run-warned.txt");
    if std::fs::read_to_string(&mark).ok().is_some_and(|s| s.trim() == stamp.to_string()) {
        return true;
    }
    let text = "First run: please read\n\n\
        The very first time you play after installing or updating, the game may stutter, hitch or show \
        glitches while it builds and warms up its shaders, pipelines and caches. This is normal.\n\n\
        Run around for a few minutes, then quit and start the game again: it should be smooth from then on.\n\n\
        The more you play, the better the frame rate and stability get, as more of the game is warmed up.";
    let _ = question(window, text, MB_OK);
    let _ = std::fs::create_dir_all(&root);
    let _ = std::fs::write(&mark, stamp.to_string());
    true
}