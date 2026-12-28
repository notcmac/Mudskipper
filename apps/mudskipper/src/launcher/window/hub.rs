//! 2026-12-17. Both vendors share the same 1.6 trial shell. Keep dialogs
//! inside the launcher, including errors received from background jobs.
//! (Since 2026-12-22 every box, toast and the like is `ask.rs`'s; what stands
//! here is what the shell itself asks, and when.)
use super::*;
use ask::Popup;
use kit::Icon;

pub(super) const WELCOME: usize = 6;
static FIRST: AtomicBool = AtomicBool::new(false);
static WAITING_FOR_FIX: AtomicBool = AtomicBool::new(false);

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
/// 2026-12-17. Only real launches create the local first-run marker.
pub(super) fn init(window: HWND, c: &Choices) {
    skin::load();
    if let Result::Ok(root) = home() {
        // (The first setup says and asks all of the welcome's, 2026-12-22.)
        FIRST.store(!root.join("ready-check-v2.txt").exists() && !setup::open(), Ordering::Release);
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
    // (And not into the opening film, 2026-12-26: the timer asks again.)
    if ask::modal() || BUSY.load(Ordering::Acquire) || OPENING.load(Ordering::Relaxed) != OPEN_IN {
        return;
    }
    // SAFETY: timer installed in init.
    unsafe {
        KillTimer(window, WELCOME);
    }
    // (Left with Escape it comes again at the next start, as before.)
    if ask::ask(window, welcome_box()) == IDOK {
        switch_page(window, Page::Checks);
        if let Result::Ok(h) = home() {
            let _ = std::fs::create_dir_all(&h);
            let _ = std::fs::write(h.join("ready-check-v2.txt"), b"seen\n");
        }
    }
}

/// The first start of a new install: where to begin.
pub(super) fn welcome_box() -> Popup {
    Popup::info(t("launcher.pop.welcome.title")).icon(Icon::Play).text(t("launcher.pop.welcome.text")).note(t("launcher.pop.welcome.note")).ok(t("launcher.pop.ready.go"))
}

/// Block only genuine requirements on a new install. Warnings are suggestions.
pub(super) fn required(s: &State) -> Option<Page> {
    if !FIRST.load(Ordering::Acquire) {
        return None;
    }
    let (a, b) = shell::summaries(s);
    // 2026-12-22. Over once the player has seen what was found ([`looked_at`]).
    if looked_at(s.page, a.known && b.known) {
        FIRST.store(false, Ordering::Release);
        return None;
    }
    if !a.known || a.problems > 0 {
        Some(Page::Checks)
    } else if !b.known || b.problems > 0 {
        Some(Page::Runtimes)
    } else {
        None
    }
}

/// 2026-12-22. Whether a new install's block ([`required`]) is over: Ready
/// Check is open (`page`) with its looks done (`known`), so the player has
/// seen what was found. Until then PLAY stayed "Finish Ready Check" for the
/// whole session where one red row was left, and not every one can be put
/// right from the page (a full disk, ray tracing off in the driver, the
/// engine's own files, whose rows the page does not show). Closing the
/// launcher and opening it again lifted the block all the same
/// (`ready-check-v2.txt` was there by then), so it held back only the players
/// who did not think of that. Play still asks about missing components
/// ([`before_play`]).
fn looked_at(page: Page, known: bool) -> bool {
    known && matches!(page, Page::Checks | Page::Runtimes)
}

// 2026-12-17. Arm only after an accepted fix. Ordinary rechecks, the
// startup scan and old status lines must never request a Windows restart.
pub(super) fn watch_fix() {
    WAITING_FOR_FIX.store(true, Ordering::Release);
}

pub(super) fn fix_result(window: HWND) {
    if !WAITING_FOR_FIX.load(Ordering::Acquire) || ask::modal() {
        return;
    }
    let report = super::super::pcchecks::report();
    if report.fixing {
        return;
    }
    WAITING_FOR_FIX.store(false, Ordering::Release);
    let Some(said) = report.said else { return };
    // No "done" box after a fix or an Undo that worked (2026-12-19, the owner:
    // (words left out)): it is said for
    // a few seconds; a failure still says why in a box.
    if said.ok && !said.text.starts_with(t("launcher.checks.done.restart")) {
        return ask::toast(window, kit::Tone::Good, &said.text);
    }
    if !said.ok {
        return ask::tell(window, Popup::trouble(t("launcher.pop.fix_failed")).text(said.text).ok(t("launcher.pop.close")));
    }
    // (While something runs Windows is not restarted: only said.)
    if BUSY.load(Ordering::Acquire) {
        return ask::toast(window, kit::Tone::Warn, &said.text);
    }
    // One question since 2026-12-22 (it was the same one twice, so that a
    // press meant for something else could not restart the PC: a box takes no
    // answer in its first moment now, and Enter and Escape are "Later").
    // Closing, Enter with no selection, or any work starting in the meantime
    // leaves Windows running.
    if !ask::yes(window, restart_box())
        || BUSY.load(Ordering::Acquire)
        || PLAYING.load(Ordering::Acquire)
        || super::super::update::installing()
    {
        return;
    }
    if let Err(e) = restart_windows() {
        ask::tell(window, ask::failed(t("launcher.pop.restart.failed"), &e.into()));
    }
}

/// A fix that Windows takes up only after a restart.
pub(super) fn restart_box() -> Popup {
    Popup::warning(t("launcher.pop.restart.title"))
        .icon(Icon::Refresh)
        .text(t("launcher.pop.restart.text"))
        .yes_danger(t("look.ask_restart.now"))
        .cancel(t("look.ask_restart.later"))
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

/// Whether a box is open, under the name it had here before 2026-12-22.
#[allow(dead_code)]
pub(super) fn modal() -> bool {
    ask::modal()
}

/// A box has gone ([`ask`]): the end of a fix may have waited for it.
pub(super) fn box_closed(window: HWND) {
    if WAITING_FOR_FIX.load(Ordering::Acquire) {
        // SAFETY: a message to our window.
        unsafe {
            PostMessageW(window, super::REFRESH, 0, 0);
        }
    }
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
        let missing: &[&str] = if view.known { &missing } else { &[] };
        if ask::yes(window, ready_box(missing, checked)) {
            if let Result::Ok(h) = home() {
                let _ = std::fs::create_dir_all(&h);
                let _ = std::fs::write(h.join("ready-check-v2.txt"), b"seen\n");
            }
            switch_page(window, if missing.is_empty() { Page::Checks } else { Page::Runtimes });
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
    let _ = ask::ask(window, first_run_box());
    let _ = std::fs::create_dir_all(&root);
    let _ = std::fs::write(&mark, stamp.to_string());
    true
}

/// Play was pressed with components missing (their names), or before Ready
/// Check was ever run: open it (Yes), or play anyway (No, which is Enter, and
/// Escape too: both went on before 2026-12-22 as well).
pub(super) fn ready_box(missing: &[&str], checked: bool) -> Popup {
    let mut popup = Popup::warning(t("launcher.pop.ready.title"));
    if !missing.is_empty() {
        popup = popup.line(tf("launcher.pop.ready.missing", &[&missing.join(", ")]), t("launcher.pop.ready.missing_about"));
    }
    if !checked {
        popup = popup.line(t("launcher.pop.ready.never"), t("launcher.pop.ready.never_about"));
    }
    popup.yes(t("launcher.pop.ready.go")).no(t("launcher.pop.ready.play"))
}

/// The first Play of each install or update (the owner's own words).
pub(super) fn first_run_box() -> Popup {
    Popup::info(t("launcher.pop.first.title")).text(t("launcher.pop.first.text")).note(t("launcher.pop.first.note")).ok(t("launcher.pop.first.go"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-22. A new install's block holds until Ready Check is open with
    /// its looks done, and is over then whatever was found.
    #[test]
    fn a_new_installs_block_is_over_once_ready_check_was_seen() {
        assert!(looked_at(Page::Checks, true) && looked_at(Page::Runtimes, true));
        // Still looking: nothing to see yet.
        assert!(!looked_at(Page::Checks, false));
        for page in [Page::Home, Page::Saves, Page::Mods, Page::Settings, Page::Info] {
            assert!(!looked_at(page, true), "{page:?}");
        }
    }
}
