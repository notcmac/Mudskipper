//! The launcher's own updates from GitHub Releases (2026-12-10).
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) dd127ce, skuza: its
//! launcher's GitHub Releases updater (`launcher/src-tauri/src/updater.rs`):
//! the newest release newer than this build, its executable checked against
//! the release's `SHA256SUMS.txt` while it downloads (only GitHub's hosts,
//! a size limit), then put in place of the running one by renaming, with a
//! roll-back where the second rename fails, and started again. Ported to
//! this launcher's own means: WinHTTP and Windows' own SHA-256 (BCrypt)
//! through `windows-sys`, as no HTTP or hash crate is in the lock file, and a
//! small JSON reader of our own. Vodka's mirror (72771cb) is not ported.
//!
//! Differences, the brief's (2026-12-10): nothing is installed without the
//! player's Yes, never in the background; the old executable is never
//! deleted (it stays beside the new one as `.old`, and an earlier `.old` goes
//! to the Recycle Bin or is renamed aside); test builds (GitHub's
//! prereleases, the release candidates) only where the player asked for
//! them; and a check that fails for any reason (the repository is private
//! for now, so GitHub answers 404 to a check without a sign-in) only says
//! "Couldn't check for updates." No token is ever sent.
//!
//! 2026-12-17 additions (ours, not ported from vodka): a signed-update path
//! (where this launcher carries an Authenticode signature, the download must
//! be trusted by Windows' own WinVerifyTrust and signed by the same subject),
//! a downgrade refusal at install time, a 6-hour background re-check after
//! the automatic start-up check, a guard keeping an active trial override
//! from installing public releases, and the release notes kept for the UI.
//! Still nothing is installed without the player's Yes; PowerShell is never
//! used, so no path is ever interpolated into a script.

use std::cmp::Ordering;
use std::io::Write as _;
use std::path::{Path, PathBuf};
// (Condvar and Duration: the 6-hour re-check's wait, 2026-12-17.)
use std::sync::{Condvar, Mutex};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::Duration;

// (`ensure`: the install-time downgrade and trial guards, 2026-12-17.)
use anyhow::{Context, Result, bail, ensure};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

// 2026-12-22. An earlier version put back (vodka v0.9.0).
pub(super) mod history;

/// Where the releases are looked for, `owner/repo` on GitHub: one constant
/// so it can be pointed elsewhere later (2026-12-10, the brief). The public
/// repository since 2026-12-12 late evening (the user: "change repo to
/// Mudskipper", "make GitHub public, were going to launch"): the old private
/// one keeps the history.
pub(super) const RELEASES: &str = "notcmac/Mudskipper";
/// Whether updates are looked for at all (2026-12-10, the launcher rework,
/// the user: "remove the check for updates - make it say coming soon as
/// github not public yet"). Off while the repository is private: nothing is
/// asked of GitHub, at the start or by a button, and the launcher says
/// updates are coming soon. Set to `true` when the repository is public:
/// everything below is kept ready for that.
// (On since 2026-12-12 late evening: the repository is public, the user:
// "make GitHub public, were going to launch". Still nothing is downloaded
// until the player says yes.)
pub(super) const LIVE: bool = true;
/// The release's executable: this name, else one named `mudskipper*.exe`
/// (the CI's release names it by its version).
const ASSET: &str = "mudskipper.exe";
/// The release's checksums, `sha256sum`'s format (vodka's name for it).
const CHECKSUMS: &str = "SHA256SUMS.txt";
/// This build's version.
const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// The largest executable taken: this one is about 70 MB with its packs.
const MAX_EXE: u64 = 1 << 30;
/// The largest release list and checksum file read.
const MAX_LIST: u64 = 8 << 20;
const MAX_SUMS: u64 = 1 << 20;
/// How often the launcher looks again after its automatic start-up check
/// (2026-12-17, the brief: a 6-hour periodic check). One thread, the
/// start-up check's own, does it; it only checks and asks, never installs.
const PERIOD: Duration = Duration::from_secs(6 * 60 * 60);
/// The most of a release's notes kept for the UI (2026-12-17): GitHub's
/// `body` is untrusted text, kept short and without control characters.
const MAX_NOTES: usize = 16 << 10;

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Release {
    /// Its version without the `v` (`1.4.0`, `1.4.0-rc.1`).
    pub(super) version: String,
    /// Its page on GitHub.
    pub(super) page: String,
    exe_name: String,
    exe_url: String,
    size: u64,
    /// `SHA256SUMS.txt`'s address; `None`: the release has none, and is not
    /// installed from here (vodka refuses one too).
    sums_url: Option<String>,
    /// A test build (GitHub's prerelease mark or a pre-release version):
    /// kept so an active trial override refuses public releases only
    /// (2026-12-17, the brief: protect the active trial).
    test_build: bool,
    /// Its release notes (GitHub's `body`), cleaned by [`clean_notes`]
    /// (2026-12-17, the brief: release notes for the UI).
    notes: String,
}

impl Release {
    /// Whether it can be installed from here: it has a checksum list.
    pub(super) fn checkable(&self) -> bool {
        self.sums_url.is_some()
    }

    /// Its release notes, plain text, possibly empty (2026-12-17).
    pub(super) fn notes(&self) -> &str {
        &self.notes
    }
}

/// The notes of the newer release the last check found, for the UI;
/// `None` where none was found (2026-12-17, the brief's small getter).
pub(super) fn release_notes() -> Option<String> {
    match seen() {
        Seen::Newer(release) if !release.notes().is_empty() => Some(release.notes),
        _ => None,
    }
}

/// GitHub's release `body` as plain text for the UI (2026-12-17): CRLF to
/// LF, control and bidirectional-override characters dropped (the text is
/// untrusted: it must not reorder what the UI draws), cut at [`MAX_NOTES`]
/// bytes on a character's edge.
fn clean_notes(raw: &str) -> String {
    let text: String = raw
        .replace("\r\n", "\n")
        .chars()
        .filter(|&c| matches!(c, '\n' | '\t') || !(c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')))
        .collect();
    if text.len() <= MAX_NOTES {
        return text;
    }
    let mut end = MAX_NOTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\u{2026}", &text[..end])
}

/// Whether a trial override is active (2026-12-17, the brief: "protect the
/// active trial from installing public updates while trial override
/// active"). Set by the launcher where the trial is switched on or off
/// ([`set_trial_override`]); while set, public releases are neither offered
/// nor installed, test builds still follow `MUD_UPDATE_TEST_BUILDS`.
static TRIAL_OVERRIDE: AtomicBool = AtomicBool::new(false);

/// Says whether a trial override is active (2026-12-17; to be called by
/// whatever turns the trial override on or off).
pub(super) fn set_trial_override(active: bool) {
    TRIAL_OVERRIDE.store(active, AtomicOrdering::Release);
}

fn trial_override() -> bool {
    TRIAL_OVERRIDE.load(AtomicOrdering::Acquire)
}

/// Whether `release` must not be installed while `trial` is active: a
/// public release over the trial (2026-12-17).
fn trial_blocks(release: &Release, trial: bool) -> bool {
    trial && !release.test_build
}

/// Whether `version` is newer than `current` (2026-12-17: refused at
/// install time too, not only when chosen, so no downgrade or reinstall of
/// the same version is ever put in place).
fn is_upgrade(version: &str, current: &str) -> bool {
    matches!((Version::parse(version), Version::parse(current)), (Some(v), Some(c)) if v > c)
}

/// What the last check found, for the PC SETUP tab.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Seen {
    #[default]
    NotYet,
    Checking,
    UpToDate,
    Newer(Release),
    Failed,
    /// Being downloaded.
    Downloading,
    /// Downloaded, checked and in this program's place: the launcher starts
    /// again with it (2026-12-18, Home's updater: shown with "Restart now"
    /// where it could not start again by itself, or a game is running).
    Ready(String),
}

static SEEN: Mutex<Seen> = Mutex::new(Seen::NotYet);
/// The download's version, bytes so far and in all, for Home's updater
/// (2026-12-18; written by the download's thread, read as the window paints).
static PROGRESS: Mutex<Option<(String, u64, u64)>> = Mutex::new(None);
/// The last install the player said yes to failed (2026-12-18): Home's
/// updater offers Retry, and says so, until the next check or install.
static INSTALL_FAILED: AtomicBool = AtomicBool::new(false);

/// The download under way: its version, bytes so far and in all.
pub(super) fn progress() -> Option<(String, u64, u64)> {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the last install the player asked for failed (2026-12-18).
pub(super) fn install_failed() -> bool {
    INSTALL_FAILED.load(AtomicOrdering::Acquire)
}
/// An update is being downloaded or put in place: Play waits.
static INSTALLING: AtomicBool = AtomicBool::new(false);
/// The executables are being renamed: the launcher is not closed meanwhile.
static SWAPPING: AtomicBool = AtomicBool::new(false);

/// Whether test builds (release candidates, GitHub's prereleases) are
/// offered too: `MUD_UPDATE_TEST_BUILDS=1` in Extra settings or the
/// environment, read as `doctor::system_checks` reads its switch. Off by
/// default: finished releases only (2026-12-10, the brief's opt-in).
pub(super) fn test_builds(c: &super::choices::Choices) -> bool {
    c.settings(false)
        .get("MUD_UPDATE_TEST_BUILDS")
        .cloned()
        .or_else(|| std::env::var("MUD_UPDATE_TEST_BUILDS").ok())
        .is_some_and(|v| v.trim() == "1")
}

/// What the last check found.
pub(super) fn seen() -> Seen {
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set(now: Seen) {
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = now;
}

/// Whether an update is being downloaded or put in place.
pub(super) fn installing() -> bool {
    INSTALLING.load(AtomicOrdering::Acquire)
}

/// Whether the executables are being renamed this moment.
pub(super) fn swapping() -> bool {
    SWAPPING.load(AtomicOrdering::Acquire)
}

/// Checks for a newer release off the window's thread, then posts
/// `window::UPDATE_CHECKED` (its `WPARAM` 1 where the player asked, 0 at the
/// start). At the start it waits 1.2 s first so the window is drawn, as
/// vodka's launcher does.
pub(super) fn check_soon(window: HWND, test_builds: bool, asked: bool) {
    // (Nothing is asked of GitHub while updates are off, [`LIVE`], 2026-12-10.)
    // (2026-12-17: "is one running" and "now one is" under one lock,
    // [`begin_check`], so the 6-hour re-check and a button press never run
    // two checks at once.)
    if !LIVE || installing() || begin_check().is_none() {
        return;
    }
    let target = window as usize;
    std::thread::spawn(move || {
        if !asked {
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
        set(found(check(test_builds)));
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, super::window::UPDATE_CHECKED, usize::from(asked), 0) };
        // 2026-12-17, the brief: after the automatic start-up check only
        // (asked=false), this same thread becomes the 6-hour re-check; the
        // flag keeps it to one such thread for the process's life.
        if !asked && !PERIODIC.swap(true, AtomicOrdering::AcqRel) {
            periodic(target, test_builds);
        }
    });
}

/// A check's result as what was seen (2026-12-17: shared by the start-up,
/// button and 6-hour checks; unchanged from the start-up check's own).
fn found(result: Result<Option<Release>>) -> Seen {
    match result {
        Ok(Some(release)) => Seen::Newer(release),
        Ok(None) => Seen::UpToDate,
        Err(e) => {
            tracing::info!(error = %format!("{e:#}"), "updates: could not check");
            Seen::Failed
        }
    }
}

/// Marks a check as begun unless one is running or an update downloading;
/// what was seen before (2026-12-17).
fn begin_check() -> Option<Seen> {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*seen, Seen::Checking | Seen::Downloading | Seen::Ready(_)) {
        return None;
    }
    INSTALL_FAILED.store(false, AtomicOrdering::Release);
    Some(std::mem::replace(&mut *seen, Seen::Checking))
}

/// The 6-hour re-check's thread has been started (2026-12-17): never two.
static PERIODIC: AtomicBool = AtomicBool::new(false);
/// Wakes and ends the 6-hour re-check (2026-12-17).
static PERIODIC_STOP: Stopper = Stopper::new();

/// Ends the 6-hour re-check at once (2026-12-17): for the window's
/// `WM_DESTROY`. Without it the re-check still ends at its next wake, as
/// it finds the window gone ([`our_window`]) and asks GitHub nothing.
pub(super) fn stop_periodic() {
    PERIODIC_STOP.stop();
}

/// A wait that can be cut short (2026-12-17).
struct Stopper {
    stopped: Mutex<bool>,
    wake: Condvar,
}

impl Stopper {
    const fn new() -> Self {
        Self { stopped: Mutex::new(false), wake: Condvar::new() }
    }

    fn stop(&self) {
        *self.stopped.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }

    /// Waits `period` unless stopped first; whether to go on.
    fn wait(&self, period: Duration) -> bool {
        let stopped = self.stopped.lock().unwrap_or_else(|e| e.into_inner());
        let (stopped, _) = self.wake.wait_timeout_while(stopped, period, |stopped| !*stopped).unwrap_or_else(|e| e.into_inner());
        !*stopped
    }
}

/// Whether `window` is still a window of this process (2026-12-17): once it
/// is destroyed the re-check stops, and a handle Windows has since given to
/// another program's window is never posted to.
fn our_window(window: HWND) -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
    let mut process = 0u32;
    // SAFETY: plain queries of a handle (any value is allowed) and a number
    // of ours to fill in.
    unsafe { IsWindow(window) != 0 && GetWindowThreadProcessId(window, &mut process) != 0 && process == GetCurrentProcessId() }
}

/// Every [`PERIOD`] while the window lives, a quiet check (2026-12-17, the
/// brief): it only says something where a release newer than any already
/// offered is found, through the same `UPDATE_CHECKED` (`WPARAM` 0) as the
/// start-up check, so the player is asked before anything is installed.
fn periodic(target: usize, test_builds: bool) {
    while PERIODIC_STOP.wait(PERIOD) {
        if !our_window(target as HWND) {
            break;
        }
        if !LIVE || installing() {
            continue;
        }
        let Some(before) = begin_check() else { continue };
        let (now, tell) = after_periodic(before, found(check(test_builds)));
        // (Only where nothing else began meanwhile: an install the player
        // said Yes to is never overwritten.)
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(*seen, Seen::Checking) {
            continue;
        }
        *seen = now;
        drop(seen);
        if tell && our_window(target as HWND) {
            // SAFETY: a message to our own window, checked just now.
            unsafe { PostMessageW(target as HWND, super::window::UPDATE_CHECKED, 0, 0) };
        }
    }
    tracing::debug!("updates: the periodic check has ended");
}

/// What a re-check leaves seen, and whether to tell the window
/// (2026-12-17): a failure keeps what was seen before (an offered release
/// is not lost to a dropped connection), and only a version not already
/// offered is told (a release the player said No to is not asked again
/// every six hours).
fn after_periodic(before: Seen, found: Seen) -> (Seen, bool) {
    match found {
        Seen::Failed => (before, false),
        Seen::Newer(release) => {
            let tell = !matches!(&before, Seen::Newer(old) if old.version == release.version);
            (Seen::Newer(release), tell)
        }
        other => (other, false),
    }
}

/// The newest release newer than this build that has an executable
/// (`test_builds`: test builds too), from GitHub's list of releases.
fn check(test_builds: bool) -> Result<Option<Release>> {
    // (2026-12-17: public releases are not offered over an active trial.)
    Ok(newest_for(&releases()?, CURRENT, test_builds, !trial_override()))
}

/// GitHub's list of the releases.
fn releases() -> Result<json::Json> {
    releases_of(20)
}

/// GitHub's list of the last `count` releases (at most 100, 2026-12-22).
fn releases_of(count: u32) -> Result<json::Json> {
    let url = format!("https://api.github.com/repos/{RELEASES}/releases?per_page={count}");
    let mut body = Vec::new();
    http::get(&url, "application/vnd.github+json", MAX_LIST, |bytes, _| {
        body.extend_from_slice(bytes);
        Ok(())
    })?;
    let text = String::from_utf8(body).context("GitHub's answer is not text")?;
    json::parse(&text)
}

/// [`newest_for`] with public releases allowed (the behaviour before
/// 2026-12-17).
#[cfg(test)]
fn newest(list: &json::Json, current: &str, test_builds: bool) -> Option<Release> {
    newest_for(list, current, test_builds, true)
}

/// The newest of `list` (GitHub's releases) newer than `current` that has an
/// executable; drafts never, test builds only with `test_builds`, public
/// releases only with `public` (2026-12-17: `false` while a trial override
/// is active).
fn newest_for(list: &json::Json, current: &str, test_builds: bool, public: bool) -> Option<Release> {
    let current = Version::parse(current)?;
    let mut best: Option<(Version, Release)> = None;
    for (version, release) in list.items().iter().filter_map(published) {
        let test = release.test_build;
        if (test && !test_builds) || (!test && !public) || version <= current || best.as_ref().is_some_and(|(b, _)| version <= *b) {
            continue;
        }
        best = Some((version, release));
    }
    best.map(|(_, release)| release)
}

/// One of GitHub's releases: `None` for a draft, one without a version for
/// its tag, or one without an executable. (Taken out of [`newest_for`],
/// 2026-12-22: [`history`] reads the same list.)
fn published(release: &json::Json) -> Option<(Version, Release)> {
    let flag = |name: &str| release.get(name).and_then(json::Json::boolean).unwrap_or(false);
    let tag = release.get("tag_name").and_then(json::Json::text)?;
    let version = Version::parse(tag)?;
    if flag("draft") {
        return None;
    }
    // (A release candidate published without GitHub's prerelease mark
    // is still a test build.)
    let test = flag("prerelease") || !version.pre.is_empty();
    let assets = release.get("assets").map(json::Json::items).unwrap_or_default();
    let name_of = |a: &json::Json| a.get("name").and_then(json::Json::text).unwrap_or_default().to_owned();
    let exe = assets.iter().find(|a| name_of(a).eq_ignore_ascii_case(ASSET)).or_else(|| {
        assets.iter().find(|a| {
            let name = name_of(a).to_ascii_lowercase();
            name.starts_with("mudskipper") && name.ends_with(".exe")
        })
    });
    let url_of = |a: &json::Json| a.get("browser_download_url").and_then(json::Json::text).map(str::to_owned);
    let (exe, exe_url) = exe.and_then(|a| Some((a, url_of(a)?)))?;
    let sums_url = assets.iter().find(|a| name_of(a).eq_ignore_ascii_case(CHECKSUMS)).and_then(url_of);
    let found = Release {
        version: tag.trim().trim_start_matches(['v', 'V']).to_owned(),
        page: release.get("html_url").and_then(json::Json::text).unwrap_or_default().to_owned(),
        exe_name: name_of(exe),
        exe_url,
        size: exe.get("size").and_then(json::Json::number).map_or(0, |n| n.max(0.0) as u64),
        sums_url,
        // (2026-12-17: for the trial guard and the UI's notes.)
        test_build: test,
        notes: clean_notes(release.get("body").and_then(json::Json::text).unwrap_or_default()),
    };
    Some((version, found))
}

/// Downloads `release` beside this program off the window's thread, then
/// posts `window::UPDATE_READY` once it is in place, or says why not. The
/// player said Yes first (`window`'s question).
pub(super) fn install_soon(window: HWND, release: Release) {
    let offered = Seen::Newer(release.clone());
    // (Home's updater offers Retry where it failed.)
    install_with(window, release, offered, true, install);
}

/// [`install_soon`] by `how`; where it fails `before` is what was seen, and
/// `retry` says whether Home's updater offers to try again (2026-12-22: an
/// earlier version is put back the same way, [`history`]).
fn install_with(window: HWND, release: Release, before: Seen, retry: bool, how: fn(&Release, &mut dyn FnMut(u64, u64)) -> Result<()>) {
    if INSTALLING.swap(true, AtomicOrdering::AcqRel) {
        return;
    }
    set(Seen::Downloading);
    INSTALL_FAILED.store(false, AtomicOrdering::Release);
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some((release.version.clone(), 0, release.size));
    let target = window as usize;
    std::thread::spawn(move || {
        let window = target as HWND;
        let mut said = std::time::Instant::now();
        let result = how(&release, &mut |done, total| {
            if said.elapsed() >= std::time::Duration::from_millis(250) {
                said = std::time::Instant::now();
                // (Home's updater draws its bar from here, 2026-12-18; the
                // status line paints the window again.)
                *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some((release.version.clone(), done, total));
                let mb = |b: u64| (b >> 20).to_string();
                super::window::status(window, &mudskipper_core::i18n::format("launcher.update.downloading", &[&release.version, &mb(done), &mb(total)]));
            }
        });
        *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
        match result {
            Ok(()) => {
                // (INSTALLING stays set: the launcher closes and starts the new one.)
                set(Seen::Ready(release.version.clone()));
                // SAFETY: a message to our window (gone: not delivered).
                unsafe { PostMessageW(window, super::window::UPDATE_READY, 0, 0) };
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "updates: not installed");
                set(before);
                INSTALL_FAILED.store(retry, AtomicOrdering::Release);
                INSTALLING.store(false, AtomicOrdering::Release);
                super::window::update_failed(window, &format!("{e:#}"));
            }
        }
    });
}

/// `path` with `suffix` after its whole name (`mudskipper.exe.old`).
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Downloads `release`'s executable beside this program as `.new`, checks
/// its SHA-256 against the release's `SHA256SUMS.txt` while it comes in, and
/// puts it in this program's place ([`swap`]). `progress`: bytes so far and
/// in all.
fn install(release: &Release, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    install_at(&own_place()?, CURRENT, release, progress)
}

/// Where this program is, unless it must not be replaced.
fn own_place() -> Result<PathBuf> {
    // 2026-12-17. Do not lose an unsigned local test kit, even when
    // test builds are enabled. The installed helpers are version-pinned.
    ensure!(option_env!("MUD_COMPONENTS_HASH").is_none(), "This local trial cannot replace itself. Keep public builds separate.");
    std::env::current_exe().context("where this launcher is")
}

/// [`install`] over the launcher `me` of version `current` (a test's own
/// copy in a folder of its own, 2026-12-18).
fn install_at(me: &Path, current: &str, release: &Release, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    // 2026-12-17, the brief: no downgrade (nor the same version again), and
    // no public release over an active trial override, even where asked
    // for; both before anything is downloaded.
    ensure!(is_upgrade(&release.version, current), "{} is not newer than this launcher ({current}); nothing was changed", release.version);
    ensure!(!trial_blocks(release, trial_override()), "a trial is active: public release {} is not installed over it; nothing was changed", release.version);
    put_in_place(me, release, progress)
}

/// `release` downloaded, checked and put in the place of the launcher `me`
/// ([`install_at`] and [`history`] have said that it may).
fn put_in_place(me: &Path, release: &Release, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    let me = me.to_path_buf();
    let sums_url = release.sums_url.as_deref().with_context(|| format!("the release has no {CHECKSUMS}: the download cannot be checked"))?;
    let mut sums = Vec::new();
    http::get(sums_url, "application/octet-stream", MAX_SUMS, |bytes, _| {
        sums.extend_from_slice(bytes);
        Ok(())
    })?;
    let expected = parse_checksum(&String::from_utf8_lossy(&sums), &release.exe_name)
        .with_context(|| format!("{CHECKSUMS} has no SHA-256 for {}", release.exe_name))?;
    let staged = with_suffix(&me, ".new");
    let mut file = std::fs::File::create(&staged).with_context(|| format!("writing {} (is the folder writable?)", staged.display()))?;
    let mut hash = sha::Sha256::new()?;
    let mut done = 0u64;
    let fetched = http::get(&release.exe_url, "application/octet-stream", MAX_EXE, |bytes, length| {
        hash.update(bytes)?;
        file.write_all(bytes).context("writing the download")?;
        done += bytes.len() as u64;
        progress(done, length.unwrap_or(release.size).max(done));
        Ok(())
    })
    .and_then(|()| file.sync_all().context("writing the download"));
    drop(file);
    let actual = fetched.and_then(|()| hash.finish());
    // (Only the download of our own is removed where it failed; the
    // executables are never deleted.)
    let actual = match actual {
        Ok(actual) => actual,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(e);
        }
    };
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = std::fs::remove_file(&staged);
        bail!("the download does not match its checksum (expected {expected}, got {actual}); nothing was changed");
    }
    // 2026-12-17, the brief: where this launcher is signed, the download
    // must be signed, trusted by Windows and by the same signer
    // ([`seal::verify`]); where it is not, the checksum alone, as before.
    if let Err(e) = seal::verify(&me, &staged) {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    swap(&me, &staged)?;
    Ok(())
}

/// Puts `staged` in `me`'s place: `me` (running; Windows lets it be renamed)
/// becomes `.old`, then `staged` takes its name; where that fails `me` is
/// renamed back (vodka's `self_replace_executable`). An earlier `.old` is
/// set aside first, never deleted ([`set_aside`]). Where the old one is now.
fn swap(me: &Path, staged: &Path) -> Result<PathBuf> {
    SWAPPING.store(true, AtomicOrdering::Release);
    let result = swap_names(me, staged);
    SWAPPING.store(false, AtomicOrdering::Release);
    result
}

fn swap_names(me: &Path, staged: &Path) -> Result<PathBuf> {
    let old = with_suffix(me, ".old");
    if old.exists() {
        set_aside(&old)?;
    }
    std::fs::rename(me, &old).with_context(|| format!("renaming {} to {}", me.display(), old.display()))?;
    if let Err(e) = std::fs::rename(staged, me) {
        let _ = std::fs::rename(&old, me);
        return Err(e).with_context(|| format!("putting the new launcher at {}", me.display()));
    }
    Ok(old)
}

/// An earlier update's `.old` executable: to the Recycle Bin where its drive
/// has one, else renamed with the time beside it (a number after where that
/// name is taken). Never deleted (2026-12-10, the brief: "Never delete the
/// old exe"). The tests never fill the player's Recycle Bin.
fn set_aside(old: &Path) -> Result<()> {
    if !cfg!(test) && has_recycle_bin(old) && recycle(old) {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let aside = (0..1000)
        .map(|n| with_suffix(old, &if n == 0 { format!("-{stamp}") } else { format!("-{stamp}-{n}") }))
        .find(|p| !p.exists())
        .context("no free name to keep the older launcher under")?;
    std::fs::rename(old, &aside).with_context(|| format!("renaming {} to {}", old.display(), aside.display()))
}

/// Whether `path`'s drive has a Recycle Bin (a file deleted "to the bin" on
/// one without is gone for good).
fn has_recycle_bin(path: &Path) -> bool {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let Some(root) = path.ancestors().last() else { return false };
    let root = super::wide(&root.to_string_lossy());
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: a NUL-terminated root and a structure of the stated size.
    unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) >= 0 }
}

/// `path` to the Recycle Bin, without a question or a window; whether it
/// went.
fn recycle(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
    // (A list of names, each NUL-ended, and a NUL after the last.)
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    // SAFETY: plain data, zero is each field's empty value.
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
    // SAFETY: the structure is filled in and its list outlives the call.
    let done = unsafe { SHFileOperationW(&mut op) } == 0 && op.fAnyOperationsAborted == 0;
    done && !path.exists()
}

/// Starts the executable now at this program's place (the new one) as
/// Explorer would, in its folder: the launcher closes after it.
pub(super) fn restart() -> Result<()> {
    let me = std::env::current_exe().context("where this launcher is")?;
    let mut start = std::process::Command::new(&me);
    if let Some(dir) = me.parent() {
        start.current_dir(dir);
    }
    start.spawn().with_context(|| format!("starting {}", me.display()))?;
    Ok(())
}

/// A version, `v1.2.3-rc.1+build` (vodka's `parse_semver`, its pre-release
/// parts compared as semantic versioning says: numbers as numbers, so
/// `rc.10` is after `rc.9`; vodka compared them as text).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split_once('+').map_or(s, |(v, _)| v);
        let (core, pre) = s.split_once('-').unwrap_or((s, ""));
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        let pre = if pre.is_empty() { Vec::new() } else { pre.split('.').map(str::to_owned).collect() };
        Some(Self { core: [major, minor, patch], pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&other.pre) {
                    let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        _ => a.cmp(b),
                    };
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The SHA-256 `SHA256SUMS.txt` gives `name` (`<64 hex>  <name>` or
/// `<hex> *<path>`, by the file's own name; vodka's `parse_checksum`),
/// lower-case.
fn parse_checksum(contents: &str, name: &str) -> Option<String> {
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), listed) = (parts.next(), parts.next().unwrap_or("").trim_start_matches('*')) else { continue };
        let base = listed.rsplit(['/', '\\']).next().unwrap_or(listed);
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && (listed.eq_ignore_ascii_case(name) || base.eq_ignore_ascii_case(name)) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Whether `url` is one of GitHub's, over HTTPS (vodka's
/// `allowed_update_url`, without its mirror): asked of every address before
/// it is fetched and of where it ended after redirects.
fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    matches!(
        host.to_ascii_lowercase().as_str(),
        "api.github.com" | "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com" | "uploads.github.com"
    )
}

/// GET over WinHTTP (2026-12-10: no HTTP crate is in the lock file).
mod http {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    use anyhow::{Context, Result, bail, ensure};
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::*;

    use super::{CURRENT, allowed};

    /// A WinHTTP handle, closed when dropped.
    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle WinHTTP gave us, closed once.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    use super::super::wide;

    fn last_error() -> u32 {
        // SAFETY: no arguments.
        unsafe { GetLastError() }
    }

    /// Fetches `url` (GitHub's alone, [`allowed`]) with `accept`, giving
    /// `each` the bytes as they come with the whole length where it is
    /// said; at most `limit` bytes. Redirects are followed by WinHTTP
    /// (HTTPS to HTTPS), and where they ended is asked of [`allowed`] too.
    pub(super) fn get(url: &str, accept: &str, limit: u64, mut each: impl FnMut(&[u8], Option<u64>) -> Result<()>) -> Result<()> {
        ensure!(allowed(url), "not one of GitHub's addresses: {url}");
        let rest = url.strip_prefix("https://").context("not HTTPS")?;
        let (host, path) = match rest.find('/') {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, "/"),
        };
        let agent = wide(&format!("Mudskipper-Launcher/{CURRENT}"));
        // SAFETY: NUL-terminated texts; no proxy named (the system's own).
        let session = Handle(unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0) });
        ensure!(!session.0.is_null(), "WinHTTP could not start (Windows error {})", last_error());
        // SAFETY: our session; times in milliseconds.
        unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000) };
        let host_w = wide(host);
        // SAFETY: our session and a NUL-terminated host name.
        let connect = Handle(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0) });
        ensure!(!connect.0.is_null(), "{host} could not be reached (Windows error {})", last_error());
        let (verb, object) = (wide("GET"), wide(path));
        // SAFETY: our connection, NUL-terminated texts; HTTP/1.1, no
        // referrer, no accept list (the header below says it).
        let request = Handle(unsafe { WinHttpOpenRequest(connect.0, verb.as_ptr(), object.as_ptr(), null(), null(), null(), WINHTTP_FLAG_SECURE) });
        ensure!(!request.0.is_null(), "{host} could not be asked (Windows error {})", last_error());
        let headers = wide(&format!("Accept: {accept}\r\nX-GitHub-Api-Version: 2022-11-28"));
        // SAFETY: our request; the headers NUL-terminated (length -1 says so).
        let sent = unsafe {
            WinHttpSendRequest(request.0, headers.as_ptr(), u32::MAX, null(), 0, 0, 0) != 0 && WinHttpReceiveResponse(request.0, null_mut()) != 0
        };
        ensure!(sent, "{host} could not be reached (Windows error {})", last_error());
        if let Some(ended) = final_url(&request) {
            ensure!(allowed(&ended), "the download was sent elsewhere: {ended}");
        }
        let status = status_code(&request).unwrap_or(0);
        if status != 200 {
            bail!("{host} answered HTTP {status}");
        }
        let length = content_length(&request);
        if let Some(length) = length {
            ensure!(length <= limit, "{length} bytes is more than the {limit} allowed");
        }
        let mut buffer = vec![0u8; 64 << 10];
        let mut total = 0u64;
        loop {
            let mut read = 0u32;
            // SAFETY: our request, a buffer of that length.
            let ok = unsafe { WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read) };
            ensure!(ok != 0, "the download broke off (Windows error {})", last_error());
            if read == 0 {
                break;
            }
            total += u64::from(read);
            ensure!(total <= limit, "more than the {limit} bytes allowed");
            each(&buffer[..read as usize], length)?;
        }
        if let Some(length) = length {
            ensure!(total == length, "the download was cut short ({total} of {length} bytes)");
        }
        Ok(())
    }

    /// `request`'s HTTP status.
    fn status_code(request: &Handle) -> Option<u32> {
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: our request; the value and its size are ours.
        let ok = unsafe {
            WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), (&raw mut value).cast(), &mut size, null_mut())
        };
        (ok != 0).then_some(value)
    }

    /// `request`'s length where it says one.
    fn content_length(request: &Handle) -> Option<u64> {
        let mut value = 0u64;
        let mut size = size_of::<u64>() as u32;
        // SAFETY: our request; the value and its size are ours.
        let ok = unsafe {
            WinHttpQueryHeaders(request.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64, null(), (&raw mut value).cast(), &mut size, null_mut())
        };
        (ok != 0).then_some(value)
    }

    /// Where `request` ended, after its redirects.
    fn final_url(request: &Handle) -> Option<String> {
        let mut buffer = vec![0u16; 4096];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: our request; the buffer and its size in bytes are ours.
        let ok = unsafe { WinHttpQueryOption(request.0, WINHTTP_OPTION_URL, buffer.as_mut_ptr().cast(), &mut size) };
        if ok == 0 {
            return None;
        }
        let n = (size as usize / 2).min(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..n]).trim_end_matches('\0').to_owned())
    }
}

/// Authenticode checks through Windows' own (2026-12-17, the brief: verify
/// the download's signature where this launcher is signed; refuse a signer
/// change). Sources: Microsoft's documentation of `WinVerifyTrust` and its
/// sample "Example C Program: Verifying the Signature of a PE File"
/// (`WINTRUST_ACTION_GENERIC_VERIFY_V2`), its support article "How to get
/// information from Authenticode signed executables" (`CryptQueryObject`,
/// the signer's certificate by issuer and serial number), and the PE/COFF
/// specification for the certificate table (data directory 4). Not from
/// vodka. WinTrust is declared here (`raw-dylib`, no import library) rather
/// than through `windows-sys`'s `Win32_Security_WinTrust`, which this
/// crate's `Cargo.toml` does not enable; Crypt32 comes from the already
/// enabled `Win32_Security_Cryptography`. No PowerShell, no new crate.
mod seal {
    use std::ffi::c_void;
    use std::io::Read as _;
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use anyhow::{Context, Result, bail, ensure};
    use windows_sys::Win32::Security::Cryptography::{
        CERT_FIND_SUBJECT_CERT, CERT_INFO, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED, CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE,
        CMSG_SIGNER_INFO, CMSG_SIGNER_INFO_PARAM, CertCloseStore, CertFindCertificateInStore, CertFreeCertificateContext, CryptMsgClose,
        CryptMsgGetParam, CryptQueryObject, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
    };
    use windows_sys::core::GUID;

    /// `WINTRUST_FILE_INFO` (wintrust.h). (Its fields are read by Windows,
    /// not by Rust: hence the `allow`.)
    #[repr(C)]
    #[allow(dead_code)]
    pub(super) struct FileInfo {
        cb_struct: u32,
        path: *const u16,
        file: *mut c_void,
        known_subject: *const GUID,
    }

    /// `WINTRUST_DATA` (wintrust.h), its union as the file choice.
    #[repr(C)]
    #[allow(dead_code)]
    pub(super) struct TrustData {
        cb_struct: u32,
        policy_callback_data: *mut c_void,
        sip_client_data: *mut c_void,
        ui_choice: u32,
        revocation_checks: u32,
        union_choice: u32,
        file: *mut FileInfo,
        state_action: u32,
        state_data: *mut c_void,
        url_reference: *mut u16,
        prov_flags: u32,
        ui_context: u32,
        signature_settings: *mut c_void,
    }

    /// `WINTRUST_ACTION_GENERIC_VERIFY_V2`: Authenticode's policy.
    const GENERIC_VERIFY_V2: GUID = GUID::from_u128(0x00aac56b_cd44_11d0_8cc2_00c04fc295ee);
    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_WHOLECHAIN: u32 = 1;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_IGNORE: u32 = 0;
    const WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT: u32 = 0x80;
    const WTD_DISABLE_MD2_MD4: u32 = 0x2000;

    #[link(name = "wintrust", kind = "raw-dylib")]
    unsafe extern "system" {
        fn WinVerifyTrust(hwnd: *mut c_void, action: *mut GUID, data: *mut c_void) -> i32;
    }

    /// What the download carries.
    #[derive(Debug, PartialEq)]
    pub(super) enum Seal {
        /// No signature at all.
        Unsigned,
        /// A signature Windows does not trust, and why.
        Untrusted(String),
        /// A trusted signature, its signer's subject name (DER).
        Trusted(Vec<u8>),
    }

    /// Whether the download may replace a launcher signed by `current`
    /// (`None`: this launcher is unsigned, the checksum alone decides, as
    /// before). The subject name is compared, not the certificate, so a
    /// renewed certificate of the same signer is taken and another signer
    /// is not.
    pub(super) fn judge(current: Option<&[u8]>, new: &Seal) -> Result<()> {
        let Some(current) = current else { return Ok(()) };
        match new {
            Seal::Unsigned => bail!("this launcher is signed but the download is not; nothing was changed"),
            Seal::Untrusted(why) => bail!("Windows does not trust the download's signature ({why}); nothing was changed"),
            Seal::Trusted(subject) if subject.as_slice() != current => {
                bail!("the download is signed by someone other than this launcher's signer; nothing was changed")
            }
            Seal::Trusted(_) => Ok(()),
        }
    }

    /// Checks `staged` against the running launcher `me` ([`judge`]).
    pub(super) fn verify(me: &Path, staged: &Path) -> Result<()> {
        if !embedded(me).context("reading this launcher's signature")? {
            tracing::info!("updates: this launcher is unsigned; the download is checked by its checksum only");
            return Ok(());
        }
        // (A signed launcher whose signer cannot be read installs nothing:
        // the check fails closed.)
        let current = subject(me).context("reading this launcher's signer")?;
        let new = if !embedded(staged).context("reading the download's signature")? {
            Seal::Unsigned
        } else {
            match trusted(staged).and_then(|()| subject(staged)) {
                Ok(subject) => Seal::Trusted(subject),
                Err(e) => Seal::Untrusted(format!("{e:#}")),
            }
        };
        judge(Some(&current), &new)
    }

    /// Whether `path` (a Windows program) has a certificate table.
    pub(super) fn embedded(path: &Path) -> Result<bool> {
        let mut head = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(64 << 10).read_to_end(&mut head))
            .with_context(|| format!("reading {}", path.display()))?;
        certificate_table(&head).with_context(|| format!("{} is not a Windows program", path.display()))
    }

    /// Whether the PE headers in `head` name a certificate table (the PE/COFF
    /// specification: data directory 4, its size non-zero); `None`: not a
    /// PE file, or cut short.
    pub(super) fn certificate_table(head: &[u8]) -> Option<bool> {
        let u16_at = |at: usize| head.get(at..at.checked_add(2)?).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let u32_at = |at: usize| head.get(at..at.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if head.get(..2)? != b"MZ" {
            return None;
        }
        let pe = u32_at(0x3C)? as usize;
        if head.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let optional = pe.checked_add(24)?;
        let (count_at, directories) = match u16_at(optional)? {
            0x10b => (optional + 92, optional + 96),
            0x20b => (optional + 108, optional + 112),
            _ => return None,
        };
        if u32_at(count_at)? <= 4 {
            return Some(false);
        }
        Some(u32_at(directories + 4 * 8 + 4)? != 0)
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    /// Whether Windows trusts `path`'s Authenticode signature: the chain
    /// to a trusted root, the revocation of every certificate but the
    /// root's (it fails closed where that cannot be learnt), no MD2/MD4,
    /// no window shown.
    pub(super) fn trusted(path: &Path) -> Result<()> {
        let name = wide_path(path);
        let mut file = FileInfo { cb_struct: size_of::<FileInfo>() as u32, path: name.as_ptr(), file: null_mut(), known_subject: null() };
        let mut data = TrustData {
            cb_struct: size_of::<TrustData>() as u32,
            policy_callback_data: null_mut(),
            sip_client_data: null_mut(),
            ui_choice: WTD_UI_NONE,
            revocation_checks: WTD_REVOKE_WHOLECHAIN,
            union_choice: WTD_CHOICE_FILE,
            file: &mut file,
            state_action: WTD_STATEACTION_IGNORE,
            state_data: null_mut(),
            url_reference: null_mut(),
            prov_flags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_DISABLE_MD2_MD4,
            ui_context: 0,
            signature_settings: null_mut(),
        };
        let mut action = GENERIC_VERIFY_V2;
        // SAFETY: filled-in structures of the stated sizes; the path is
        // NUL-terminated and outlives the call; no state is kept (IGNORE).
        let status = unsafe { WinVerifyTrust(null_mut(), &mut action, (&raw mut data).cast()) };
        ensure!(status == 0, "WinVerifyTrust {:#010x}", status as u32);
        Ok(())
    }

    /// Calls its closure when dropped: Crypt32's handles given back once.
    struct Closing<F: FnMut()>(F);

    impl<F: FnMut()> Drop for Closing<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }

    /// The subject name (DER) of the certificate that signed `path`
    /// (its primary signer).
    pub(super) fn subject(path: &Path) -> Result<Vec<u8>> {
        let name = wide_path(path);
        let (mut encoding, mut content, mut format) = (0, 0, 0);
        let (mut store, mut message) = (null_mut(), null_mut());
        // SAFETY: a NUL-terminated path and places of ours to fill in.
        let ok = unsafe {
            CryptQueryObject(
                CERT_QUERY_OBJECT_FILE,
                name.as_ptr().cast(),
                CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
                CERT_QUERY_FORMAT_FLAG_BINARY,
                0,
                &mut encoding,
                &mut content,
                &mut format,
                &mut store,
                &mut message,
                null_mut(),
            )
        };
        ensure!(ok != 0, "no embedded signature could be read");
        // SAFETY: handles CryptQueryObject gave us, each closed once.
        let _store = Closing(move || unsafe {
            CertCloseStore(store, 0);
        });
        // SAFETY: as above.
        let _message = Closing(move || unsafe {
            CryptMsgClose(message);
        });
        let mut size = 0u32;
        // SAFETY: our message; asked for the size first.
        let ok = unsafe { CryptMsgGetParam(message, CMSG_SIGNER_INFO_PARAM, 0, null_mut(), &mut size) };
        ensure!(ok != 0 && size as usize >= size_of::<CMSG_SIGNER_INFO>(), "the signature has no signer");
        // (u64s: the structure's alignment.)
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: our message and a buffer of at least `size` bytes.
        let ok = unsafe { CryptMsgGetParam(message, CMSG_SIGNER_INFO_PARAM, 0, buffer.as_mut_ptr().cast(), &mut size) };
        ensure!(ok != 0, "the signature's signer could not be read");
        // SAFETY: Crypt32 filled the aligned buffer with a CMSG_SIGNER_INFO
        // whose pointers point into it; it lives until the end.
        let signer = unsafe { &*buffer.as_ptr().cast::<CMSG_SIGNER_INFO>() };
        // SAFETY: plain data, zero is each field's empty value.
        let mut info: CERT_INFO = unsafe { std::mem::zeroed() };
        info.Issuer = signer.Issuer;
        info.SerialNumber = signer.SerialNumber;
        // SAFETY: our store; the issuer and serial point into `buffer`.
        let cert = unsafe {
            CertFindCertificateInStore(store, X509_ASN_ENCODING | PKCS_7_ASN_ENCODING, 0, CERT_FIND_SUBJECT_CERT, (&raw const info).cast(), null())
        };
        ensure!(!cert.is_null(), "the signer's certificate is not in the signature");
        // SAFETY: the context CertFindCertificateInStore gave us, freed once.
        let _cert = Closing(move || unsafe {
            CertFreeCertificateContext(cert);
        });
        // SAFETY: a valid context; its certificate information and subject
        // blob are Crypt32's, read before the context is freed.
        let subject = unsafe {
            let info = (*cert).pCertInfo;
            ensure!(!info.is_null(), "the signer's certificate cannot be read");
            let blob = (*info).Subject;
            ensure!(!blob.pbData.is_null() && blob.cbData > 0, "the signer's certificate has no subject");
            std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec()
        };
        Ok(subject)
    }
}

/// SHA-256 through Windows' own (BCrypt; 2026-12-10: no hash crate with it
/// is in the lock file), in pieces as the download comes in.
mod sha {
    use std::ptr::{null, null_mut};

    use anyhow::{Result, ensure};
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash,
        BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
    };

    pub(super) struct Sha256 {
        algorithm: BCRYPT_ALG_HANDLE,
        hash: BCRYPT_HASH_HANDLE,
    }

    impl Sha256 {
        pub(super) fn new() -> Result<Self> {
            let mut algorithm = null_mut();
            // SAFETY: a handle to be filled in; Windows' own provider.
            let status = unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_SHA256_ALGORITHM, null(), 0) };
            ensure!(status >= 0, "Windows' SHA-256 could not be opened ({status:#x})");
            let mut hash = null_mut();
            // SAFETY: our provider; the hash keeps its own memory (no buffer
            // given, as Windows 7 and later allow).
            let status = unsafe { BCryptCreateHash(algorithm, &mut hash, null_mut(), 0, null(), 0, 0) };
            let made = Self { algorithm, hash: if status >= 0 { hash } else { null_mut() } };
            ensure!(status >= 0, "Windows' SHA-256 could not be started ({status:#x})");
            Ok(made)
        }

        pub(super) fn update(&mut self, bytes: &[u8]) -> Result<()> {
            for piece in bytes.chunks(1 << 30) {
                // SAFETY: our hash, and bytes of that length.
                let status = unsafe { BCryptHashData(self.hash, piece.as_ptr(), piece.len() as u32, 0) };
                ensure!(status >= 0, "Windows' SHA-256 failed ({status:#x})");
            }
            Ok(())
        }

        /// The hash in lower-case hex.
        pub(super) fn finish(self) -> Result<String> {
            let mut out = [0u8; 32];
            // SAFETY: our hash; 32 bytes for SHA-256.
            let status = unsafe { BCryptFinishHash(self.hash, out.as_mut_ptr(), out.len() as u32, 0) };
            ensure!(status >= 0, "Windows' SHA-256 failed ({status:#x})");
            Ok(out.iter().map(|b| format!("{b:02x}")).collect())
        }
    }

    impl Drop for Sha256 {
        fn drop(&mut self) {
            // SAFETY: handles of ours, each given back once.
            unsafe {
                if !self.hash.is_null() {
                    BCryptDestroyHash(self.hash);
                }
                BCryptCloseAlgorithmProvider(self.algorithm, 0);
            }
        }
    }
}

/// A small JSON reader for GitHub's list of releases (2026-12-10: no JSON
/// crate is in the lock file): every value kept, objects in their order.
// Seen by the launcher's other modules since 2026-12-11: the PC Checks
// page's recommended settings (`super::recommend`) read cmac's
// `recommend --json` with it, so there is one JSON reader, not two.
pub(super) mod json {
    use anyhow::{Context, Result, bail, ensure};

    // (The launcher's, not only the updater's, since 2026-12-11.)
    #[derive(Clone, Debug, PartialEq)]
    pub(in crate::launcher) enum Json {
        Null,
        Bool(bool),
        Number(f64),
        Text(String),
        List(Vec<Json>),
        Map(Vec<(String, Json)>),
    }

    impl Json {
        pub(in crate::launcher) fn get(&self, key: &str) -> Option<&Json> {
            match self {
                Json::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
                _ => None,
            }
        }

        pub(in crate::launcher) fn items(&self) -> &[Json] {
            match self {
                Json::List(items) => items,
                _ => &[],
            }
        }

        pub(in crate::launcher) fn text(&self) -> Option<&str> {
            match self {
                Json::Text(s) => Some(s),
                _ => None,
            }
        }

        pub(super) fn boolean(&self) -> Option<bool> {
            match self {
                Json::Bool(b) => Some(*b),
                _ => None,
            }
        }

        pub(in crate::launcher) fn number(&self) -> Option<f64> {
            match self {
                Json::Number(n) => Some(*n),
                _ => None,
            }
        }
    }

    /// The deepest nesting read (GitHub's releases are four deep).
    const DEPTH: usize = 64;

    pub(in crate::launcher) fn parse(text: &str) -> Result<Json> {
        let mut p = Parser { s: text.as_bytes(), at: 0 };
        let value = p.value(0)?;
        p.space();
        ensure!(p.at == p.s.len(), "more after the JSON at byte {}", p.at);
        Ok(value)
    }

    struct Parser<'a> {
        s: &'a [u8],
        at: usize,
    }

    impl Parser<'_> {
        fn space(&mut self) {
            while matches!(self.s.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                self.at += 1;
            }
        }

        fn eat(&mut self, b: u8) -> bool {
            let here = self.s.get(self.at) == Some(&b);
            self.at += usize::from(here);
            here
        }

        fn value(&mut self, depth: usize) -> Result<Json> {
            ensure!(depth < DEPTH, "JSON nested too deep");
            self.space();
            match self.s.get(self.at) {
                Some(b'{') => {
                    self.at += 1;
                    let mut entries = Vec::new();
                    self.space();
                    if self.eat(b'}') {
                        return Ok(Json::Map(entries));
                    }
                    loop {
                        self.space();
                        let key = self.string()?;
                        self.space();
                        ensure!(self.eat(b':'), "no ':' at byte {}", self.at);
                        let value = self.value(depth + 1)?;
                        entries.push((key, value));
                        self.space();
                        if self.eat(b',') {
                            continue;
                        }
                        ensure!(self.eat(b'}'), "no '}}' at byte {}", self.at);
                        return Ok(Json::Map(entries));
                    }
                }
                Some(b'[') => {
                    self.at += 1;
                    let mut items = Vec::new();
                    self.space();
                    if self.eat(b']') {
                        return Ok(Json::List(items));
                    }
                    loop {
                        items.push(self.value(depth + 1)?);
                        self.space();
                        if self.eat(b',') {
                            continue;
                        }
                        ensure!(self.eat(b']'), "no ']' at byte {}", self.at);
                        return Ok(Json::List(items));
                    }
                }
                Some(b'"') => Ok(Json::Text(self.string()?)),
                Some(b't') => self.word("true", Json::Bool(true)),
                Some(b'f') => self.word("false", Json::Bool(false)),
                Some(b'n') => self.word("null", Json::Null),
                Some(b'-' | b'0'..=b'9') => {
                    let start = self.at;
                    while matches!(self.s.get(self.at), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
                        self.at += 1;
                    }
                    let digits = std::str::from_utf8(&self.s[start..self.at]).context("a number")?;
                    Ok(Json::Number(digits.parse().with_context(|| format!("not a number: {digits}"))?))
                }
                _ => bail!("not JSON at byte {}", self.at),
            }
        }

        fn word(&mut self, word: &str, value: Json) -> Result<Json> {
            ensure!(self.s[self.at..].starts_with(word.as_bytes()), "not JSON at byte {}", self.at);
            self.at += word.len();
            Ok(value)
        }

        fn hex4(&mut self) -> Result<u32> {
            let digits = self.s.get(self.at..self.at + 4).context("a \\u escape cut short")?;
            self.at += 4;
            let digits = std::str::from_utf8(digits).context("a \\u escape")?;
            u32::from_str_radix(digits, 16).with_context(|| format!("not a \\u escape: {digits}"))
        }

        fn string(&mut self) -> Result<String> {
            ensure!(self.eat(b'"'), "no '\"' at byte {}", self.at);
            let mut out = Vec::new();
            loop {
                let Some(&b) = self.s.get(self.at) else { bail!("a JSON string cut short") };
                self.at += 1;
                match b {
                    b'"' => return String::from_utf8(out).context("a JSON string not in UTF-8"),
                    b'\\' => {
                        let Some(&e) = self.s.get(self.at) else { bail!("a JSON string cut short") };
                        self.at += 1;
                        let c = match e {
                            b'"' => '"',
                            b'\\' => '\\',
                            b'/' => '/',
                            b'b' => '\u{8}',
                            b'f' => '\u{c}',
                            b'n' => '\n',
                            b'r' => '\r',
                            b't' => '\t',
                            b'u' => {
                                let high = self.hex4()?;
                                let code = if (0xD800..0xDC00).contains(&high) && self.s[self.at..].starts_with(b"\\u") {
                                    self.at += 2;
                                    let low = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&low) { 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00) } else { 0xFFFD }
                                } else {
                                    high
                                };
                                char::from_u32(code).unwrap_or('\u{FFFD}')
                            }
                            _ => bail!("a bad escape at byte {}", self.at),
                        };
                        let mut utf8 = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
                    }
                    _ => out.push(b),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vodka's test of its version order (dd127ce), with pre-release numbers
    /// compared as numbers.
    #[test]
    fn versions_are_ordered_with_their_v_and_test_builds() {
        let newer = |current: &str, latest: &str| match (Version::parse(current), Version::parse(latest)) {
            (Some(c), Some(l)) => l > c,
            _ => false,
        };
        assert!(newer("1.3.0", "1.4.0"));
        assert!(newer("1.3.0", "v1.4.0"));
        assert!(newer("1.2.9", "1.2.10"));
        assert!(newer("1.4.0-rc.1", "1.4.0"));
        assert!(newer("1.4.0-rc.9", "1.4.0-rc.10"), "numbers as numbers");
        assert!(!newer("1.3.0", "1.3.0"));
        assert!(!newer("1.3.0", "1.2.9"));
        assert!(!newer("1.3.0", "1.3.0-rc.1"));
        assert!(!newer("1.3.0", "not-a-version"));
        assert!(newer("1.3.0", "v1.3.1+build.7"));
    }

    /// Vodka's checksum lines (dd127ce): two spaces or a star and a path,
    /// upper- or lower-case; a bad hash is no hash.
    #[test]
    fn checksum_lines_are_read() {
        let hash = "6d8e088e9e26c112fccf49f4655b974637f537947412da59fe8942ec71a720ae";
        let text = format!("# release sums\n{hash}  mudskipper.exe\n");
        assert_eq!(parse_checksum(&text, "mudskipper.exe").as_deref(), Some(hash));
        let star = format!("{} *dist/mudskipper.exe\n", hash.to_uppercase());
        assert_eq!(parse_checksum(&star, "MUDSKIPPER.EXE").as_deref(), Some(hash));
        assert_eq!(parse_checksum(&format!("{hash}  other.exe\n"), "mudskipper.exe"), None);
        assert_eq!(parse_checksum("badhash  mudskipper.exe", "mudskipper.exe"), None);
    }

    /// Only GitHub's hosts over HTTPS (vodka's, without its mirror).
    #[test]
    fn only_githubs_addresses_are_fetched() {
        assert!(allowed("https://api.github.com/repos/a/b/releases"));
        assert!(allowed("https://github.com/a/b/releases/download/v1.4.0/mudskipper.exe"));
        assert!(allowed("https://release-assets.githubusercontent.com/x?sig=1"));
        assert!(allowed("https://objects.githubusercontent.com/abc"));
        assert!(!allowed("http://github.com/a/b"));
        assert!(!allowed("https://github.com.evil.example/x.exe"));
        assert!(!allowed("https://evil.example.com/mudskipper.exe"));
    }

    #[test]
    fn json_is_read() {
        let v = json::parse(r#" {"a": [1, -2.5e1, true, false, null], "b": "x\"\\\/\né😀", "c": {}} "#).unwrap();
        assert_eq!(v.get("a").unwrap().items().len(), 5);
        assert_eq!(v.get("a").unwrap().items()[1].number(), Some(-25.0));
        assert_eq!(v.get("b").unwrap().text(), Some("x\"\\/\n\u{e9}\u{1F600}"));
        assert_eq!(v.get("c"), Some(&json::Json::Map(Vec::new())));
        for bad in ["", "{", "[1,]", "{\"a\" 1}", "tru", "\"cut", "[1] 2"] {
            assert!(json::parse(bad).is_err(), "{bad}");
        }
        let deep = "[".repeat(100) + &"]".repeat(100);
        assert!(json::parse(&deep).is_err(), "nested too deep");
    }

    fn release(tag: &str, prerelease: bool, assets: &[&str]) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|n| format!(r#"{{"name":"{n}","size":70000000,"browser_download_url":"https://github.com/o/r/releases/download/{tag}/{n}"}}"#))
            .collect();
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":{prerelease},"html_url":"https://github.com/o/r/releases/tag/{tag}","body":"notes","assets":[{}]}}"#,
            assets.join(",")
        )
    }

    /// The newest release newer than this build with an executable; test
    /// builds only where asked for; one without checksums is found but not
    /// installable.
    #[test]
    fn the_newest_release_is_chosen() {
        let list = format!(
            "[{},{},{},{},{}]",
            release("v1.5.0-rc.1", true, &["mudskipper.exe", "SHA256SUMS.txt"]),
            release("v1.4.1", false, &["notes.txt"]),
            release("v1.4.0", false, &["mudskipper-v1.4.0.exe", "SHA256SUMS.txt"]),
            release("v1.3.0", false, &["mudskipper.exe", "SHA256SUMS.txt"]),
            release("v1.2.0", false, &["mudskipper.exe"]),
        );
        let list = json::parse(&list).unwrap();
        let stable = newest(&list, "1.3.0", false).unwrap();
        assert_eq!((stable.version.as_str(), stable.exe_name.as_str()), ("1.4.0", "mudskipper-v1.4.0.exe"));
        assert!(stable.checkable() && stable.page.ends_with("/v1.4.0"));
        let test = newest(&list, "1.3.0", true).unwrap();
        assert_eq!(test.version, "1.5.0-rc.1");
        assert_eq!(newest(&list, "1.5.0", true), None, "nothing newer");
        let unchecked = json::parse(&format!("[{}]", release("v2.0.0", false, &["mudskipper.exe"]))).unwrap();
        assert!(!newest(&unchecked, "1.3.0", false).unwrap().checkable());
        // A release candidate without GitHub's prerelease mark is a test build.
        let rc = json::parse(&format!("[{}]", release("v2.0.0-rc.2", false, &["mudskipper.exe"]))).unwrap();
        assert_eq!(newest(&rc, "1.3.0", false), None);
    }

    /// Windows' SHA-256 gives the known answer, in pieces as in one.
    #[test]
    fn sha256_is_windows_own_and_right() {
        let mut h = sha::Sha256::new().unwrap();
        h.update(b"a").unwrap();
        h.update(b"bc").unwrap();
        assert_eq!(h.finish().unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha::Sha256::new().unwrap().finish().unwrap(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    /// The new executable takes the old one's name, the old one is kept as
    /// `.old` and an earlier `.old` is set aside, never deleted; where the
    /// new one cannot be put in place the old one is put back.
    #[test]
    fn the_swap_keeps_the_old_executable() {
        let dir = tempfile::tempdir().unwrap();
        let me = dir.path().join("launcher.exe");
        let staged = with_suffix(&me, ".new");
        std::fs::write(&me, b"v1").unwrap();
        std::fs::write(&staged, b"v2").unwrap();
        let old = swap(&me, &staged).unwrap();
        assert_eq!(std::fs::read(&me).unwrap(), b"v2");
        assert_eq!(std::fs::read(&old).unwrap(), b"v1");
        assert!(!staged.exists());
        // Again: the first `.old` is set aside (renamed in the tests; the
        // Recycle Bin where there is one otherwise), the second kept as `.old`.
        std::fs::write(&staged, b"v3").unwrap();
        swap(&me, &staged).unwrap();
        assert_eq!(std::fs::read(&me).unwrap(), b"v3");
        assert_eq!(std::fs::read(&old).unwrap(), b"v2");
        let aside = |content: &[u8]| {
            std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| {
                e.file_name().to_string_lossy().starts_with("launcher.exe.old-") && std::fs::read(e.path()).unwrap() == content
            })
        };
        assert!(aside(b"v1"), "the first one is kept aside");
        // No new one to put in place: the old one is put back, and the one
        // set aside meanwhile is kept too.
        assert!(swap(&me, &staged).is_err());
        assert_eq!(std::fs::read(&me).unwrap(), b"v3");
        assert!(aside(b"v1") && aside(b"v2"));
        assert!(!swapping());
    }

    // --- 2026-12-17 additions (ours): notes, trial guard, downgrade,
    // periodic check, signatures. ---

    /// The notes are kept, and cleaned (2026-12-17).
    /// The updater from end to end against the real releases (2026-12-18,
    /// the user: "can you verify that the update feature works too"): a
    /// launcher of 1.5.3 in a folder of its own finds the newest public
    /// release, downloads it checked against its `SHA256SUMS.txt` and takes
    /// it in its place, the old one kept; and this build finds nothing newer
    /// than itself. Needs the internet: `--ignored`.
    #[test]
    #[ignore = "downloads the newest release from GitHub"]
    fn the_live_releases_update_an_older_launcher() {
        let list = releases().unwrap();
        let release = newest_for(&list, "1.5.3", false, true).expect("a release newer than 1.5.3");
        assert!(release.checkable() && !release.test_build, "{release:?}");
        assert!(newest_for(&list, CURRENT, false, true).is_none_or(|r| is_upgrade(&r.version, CURRENT)));
        let tmp = tempfile::tempdir().unwrap();
        let me = tmp.path().join("mudskipper.exe");
        // (A real, unsigned program for the old one: the signature check reads it.)
        let old = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        std::fs::write(&me, &old).unwrap();
        let mut last = (0, 0);
        install_at(&me, "1.5.3", &release, &mut |done, total| last = (done, total)).unwrap();
        assert!(last.0 > 0 && last.0 == last.1 && last.0 == release.size, "{last:?} of {}", release.size);
        let new = std::fs::read(&me).unwrap();
        assert!(new.starts_with(b"MZ") && new.len() as u64 == release.size);
        assert!(std::fs::read(with_suffix(&me, ".old")).unwrap() == old, "the old launcher is kept as it was");
        assert!(!with_suffix(&me, ".new").exists());
        // Not again: the same version over itself, nor an older one.
        assert!(install_at(&me, &release.version, &release, &mut |_, _| {}).is_err());
        println!("updated 1.5.3 to {} ({} bytes), checksum matched", release.version, release.size);
    }

    #[test]
    fn release_notes_are_kept_and_cleaned() {
        let list = json::parse(&format!("[{}]", release("v1.4.0", false, &["mudskipper.exe", "SHA256SUMS.txt"]))).unwrap();
        assert_eq!(newest(&list, "1.3.0", false).unwrap().notes(), "notes");
        assert_eq!(clean_notes("a\r\nb\u{7}\tc\u{202E}d\u{2066}"), "a\nb\tcd");
        let long = clean_notes(&"\u{e9}".repeat(MAX_NOTES));
        assert!(long.len() <= MAX_NOTES + 3 && long.ends_with('\u{2026}'));
    }

    /// Over an active trial, public releases are neither offered nor
    /// installed; test builds still follow their switch (2026-12-17).
    #[test]
    fn an_active_trial_refuses_public_releases() {
        let list = format!(
            "[{},{}]",
            release("v1.5.0", false, &["mudskipper.exe", "SHA256SUMS.txt"]),
            release("v1.5.0-rc.2", true, &["mudskipper.exe", "SHA256SUMS.txt"]),
        );
        let list = json::parse(&list).unwrap();
        assert_eq!(newest_for(&list, "1.4.0", false, false), None);
        assert_eq!(newest_for(&list, "1.4.0", true, false).unwrap().version, "1.5.0-rc.2");
        let public = newest_for(&list, "1.4.0", false, true).unwrap();
        assert!(trial_blocks(&public, true) && !trial_blocks(&public, false));
        assert!(!trial_blocks(&newest_for(&list, "1.4.0", true, false).unwrap(), true));
    }

    /// No downgrade nor reinstall at install time (2026-12-17).
    #[test]
    fn only_upgrades_are_installed() {
        assert!(is_upgrade("1.4.0", "1.3.9"));
        assert!(is_upgrade("1.4.0", "1.4.0-rc.3"));
        assert!(!is_upgrade("1.4.0", "1.4.0"));
        assert!(!is_upgrade("1.3.0", "1.4.0"));
        assert!(!is_upgrade("1.4.0-rc.1", "1.4.0"));
        assert!(!is_upgrade("junk", "1.4.0"));
    }

    /// The re-check: six hours; a failure keeps the offer; only a version
    /// not already offered is told (2026-12-17).
    #[test]
    fn the_periodic_check_asks_once_per_version() {
        assert_eq!(PERIOD, Duration::from_secs(21_600));
        let list = json::parse(&format!("[{},{}]", release("v1.5.0", false, &["mudskipper.exe"]), release("v1.6.0", false, &["mudskipper.exe"]))).unwrap();
        let v16 = newest(&list, "1.4.0", false).unwrap();
        let mut v15 = v16.clone();
        v15.version = "1.5.0".into();
        assert_eq!(after_periodic(Seen::Newer(v15.clone()), Seen::Failed), (Seen::Newer(v15.clone()), false));
        assert_eq!(after_periodic(Seen::Newer(v15.clone()), Seen::Newer(v15.clone())), (Seen::Newer(v15.clone()), false));
        assert_eq!(after_periodic(Seen::Newer(v15), Seen::Newer(v16.clone())), (Seen::Newer(v16.clone()), true));
        assert_eq!(after_periodic(Seen::UpToDate, Seen::Newer(v16.clone())), (Seen::Newer(v16), true));
        assert_eq!(after_periodic(Seen::Failed, Seen::UpToDate), (Seen::UpToDate, false));
    }

    /// The re-check's wait ends at once when stopped, and goes on when not
    /// (2026-12-17).
    #[test]
    fn the_periodic_wait_stops_at_once() {
        let stopper = std::sync::Arc::new(Stopper::new());
        assert!(stopper.wait(Duration::from_millis(1)), "not stopped: go on");
        let waiting = std::sync::Arc::clone(&stopper);
        let started = std::time::Instant::now();
        let thread = std::thread::spawn(move || waiting.wait(Duration::from_secs(3600)));
        std::thread::sleep(Duration::from_millis(50));
        stopper.stop();
        assert!(!thread.join().unwrap(), "stopped: end");
        assert!(started.elapsed() < Duration::from_secs(60));
        assert!(!stopper.wait(Duration::from_secs(3600)), "stays stopped");
    }

    /// A gone window is not ours (2026-12-17).
    #[test]
    fn a_gone_window_is_not_ours() {
        assert!(!our_window(std::ptr::null_mut()));
    }

    /// A PE header with and without a certificate table (2026-12-17).
    fn pe(magic: u16, security_size: u32) -> Vec<u8> {
        let mut head = vec![0u8; 0x400];
        head[..2].copy_from_slice(b"MZ");
        head[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        head[0x80..0x84].copy_from_slice(b"PE\0\0");
        let optional = 0x80 + 24;
        head[optional..optional + 2].copy_from_slice(&magic.to_le_bytes());
        let (count, dirs) = if magic == 0x20b { (optional + 108, optional + 112) } else { (optional + 92, optional + 96) };
        head[count..count + 4].copy_from_slice(&16u32.to_le_bytes());
        head[dirs + 36..dirs + 40].copy_from_slice(&security_size.to_le_bytes());
        head
    }

    #[test]
    fn the_certificate_table_is_found() {
        use seal::certificate_table;
        assert_eq!(certificate_table(&pe(0x20b, 0x1234)), Some(true));
        assert_eq!(certificate_table(&pe(0x20b, 0)), Some(false));
        assert_eq!(certificate_table(&pe(0x10b, 0x10)), Some(true));
        assert_eq!(certificate_table(&pe(0x10b, 0)), Some(false));
        assert_eq!(certificate_table(b"not a program"), None);
        assert_eq!(certificate_table(&pe(0x20b, 1)[..0x90]), None, "cut short");
        let mut bad = pe(0x20b, 1);
        bad[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(certificate_table(&bad), None);
    }

    /// The signer rules (2026-12-17): unsigned launcher, checksum only;
    /// signed launcher, a trusted download by the same subject only.
    #[test]
    fn a_signed_launcher_takes_only_its_own_signer() {
        use seal::{Seal, judge};
        let ours: &[u8] = b"CN=ours";
        assert!(judge(None, &Seal::Unsigned).is_ok(), "the old checksum-only path");
        assert!(judge(None, &Seal::Untrusted("x".into())).is_ok());
        assert!(judge(Some(ours), &Seal::Trusted(ours.to_vec())).is_ok());
        assert!(judge(Some(ours), &Seal::Unsigned).is_err());
        assert!(judge(Some(ours), &Seal::Untrusted("0x800b0109".into())).is_err());
        assert!(judge(Some(ours), &Seal::Trusted(b"CN=someone else".to_vec())).is_err());
    }

    /// Windows' check runs and refuses an unsigned file; this test program
    /// is read as a Windows program (2026-12-17).
    #[test]
    fn windows_refuses_an_unsigned_download() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("launcher.exe.new");
        std::fs::write(&staged, pe(0x20b, 0)).unwrap();
        assert!(seal::trusted(&staged).is_err());
        assert!(!seal::embedded(&staged).unwrap());
        assert!(seal::subject(&staged).is_err());
        let me = std::env::current_exe().unwrap();
        if !seal::embedded(&me).unwrap() {
            assert!(seal::verify(&me, &staged).is_ok(), "unsigned: checksum only, as before");
        } else {
            assert!(seal::verify(&me, &staged).is_err(), "signed: an unsigned download is refused");
        }
    }

    /// `WINTRUST_DATA` and `WINTRUST_FILE_INFO` have Windows' sizes
    /// (2026-12-17).
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn wintrust_structures_have_windows_sizes() {
        assert_eq!(size_of::<seal::TrustData>(), 88);
        assert_eq!(size_of::<seal::FileInfo>(), 32);
    }
}
