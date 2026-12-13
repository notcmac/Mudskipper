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

use std::cmp::Ordering;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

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
}

impl Release {
    /// Whether it can be installed from here: it has a checksum list.
    pub(super) fn checkable(&self) -> bool {
        self.sums_url.is_some()
    }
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
}

static SEEN: Mutex<Seen> = Mutex::new(Seen::NotYet);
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
    if !LIVE || matches!(seen(), Seen::Checking | Seen::Downloading) || installing() {
        return;
    }
    set(Seen::Checking);
    let target = window as usize;
    std::thread::spawn(move || {
        if !asked {
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
        let found = match check(test_builds) {
            Ok(Some(release)) => Seen::Newer(release),
            Ok(None) => Seen::UpToDate,
            Err(e) => {
                tracing::info!(error = %format!("{e:#}"), "updates: could not check");
                Seen::Failed
            }
        };
        set(found);
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { PostMessageW(target as HWND, super::window::UPDATE_CHECKED, usize::from(asked), 0) };
    });
}

/// The newest release newer than this build that has an executable
/// (`test_builds`: test builds too), from GitHub's list of releases.
fn check(test_builds: bool) -> Result<Option<Release>> {
    let url = format!("https://api.github.com/repos/{RELEASES}/releases?per_page=20");
    let mut body = Vec::new();
    http::get(&url, "application/vnd.github+json", MAX_LIST, |bytes, _| {
        body.extend_from_slice(bytes);
        Ok(())
    })?;
    let text = String::from_utf8(body).context("GitHub's answer is not text")?;
    Ok(newest(&json::parse(&text)?, CURRENT, test_builds))
}

/// The newest of `list` (GitHub's releases) newer than `current` that has an
/// executable; drafts never, test builds only with `test_builds`.
fn newest(list: &json::Json, current: &str, test_builds: bool) -> Option<Release> {
    let current = Version::parse(current)?;
    let mut best: Option<(Version, Release)> = None;
    for release in list.items() {
        let flag = |name: &str| release.get(name).and_then(json::Json::boolean).unwrap_or(false);
        let Some(tag) = release.get("tag_name").and_then(json::Json::text) else { continue };
        let Some(version) = Version::parse(tag) else { continue };
        // (A release candidate published without GitHub's prerelease mark
        // is still a test build.)
        let test = flag("prerelease") || !version.pre.is_empty();
        if flag("draft") || (test && !test_builds) || version <= current {
            continue;
        }
        let assets = release.get("assets").map(json::Json::items).unwrap_or_default();
        let name_of = |a: &json::Json| a.get("name").and_then(json::Json::text).unwrap_or_default().to_owned();
        let exe = assets.iter().find(|a| name_of(a).eq_ignore_ascii_case(ASSET)).or_else(|| {
            assets.iter().find(|a| {
                let name = name_of(a).to_ascii_lowercase();
                name.starts_with("mudskipper") && name.ends_with(".exe")
            })
        });
        let url_of = |a: &json::Json| a.get("browser_download_url").and_then(json::Json::text).map(str::to_owned);
        let Some((exe, exe_url)) = exe.and_then(|a| Some((a, url_of(a)?))) else { continue };
        let sums_url = assets.iter().find(|a| name_of(a).eq_ignore_ascii_case(CHECKSUMS)).and_then(url_of);
        if best.as_ref().is_some_and(|(b, _)| version <= *b) {
            continue;
        }
        let found = Release {
            version: tag.trim().trim_start_matches(['v', 'V']).to_owned(),
            page: release.get("html_url").and_then(json::Json::text).unwrap_or_default().to_owned(),
            exe_name: name_of(exe),
            exe_url,
            size: exe.get("size").and_then(json::Json::number).map_or(0, |n| n.max(0.0) as u64),
            sums_url,
        };
        best = Some((version, found));
    }
    best.map(|(_, release)| release)
}

/// Downloads `release` beside this program off the window's thread, then
/// posts `window::UPDATE_READY` once it is in place, or says why not. The
/// player said Yes first (`window`'s question).
pub(super) fn install_soon(window: HWND, release: Release) {
    if INSTALLING.swap(true, AtomicOrdering::AcqRel) {
        return;
    }
    set(Seen::Downloading);
    let target = window as usize;
    std::thread::spawn(move || {
        let window = target as HWND;
        let mut said = std::time::Instant::now();
        let result = install(&release, |done, total| {
            if said.elapsed() >= std::time::Duration::from_millis(250) {
                said = std::time::Instant::now();
                let mb = |b: u64| (b >> 20).to_string();
                super::window::status(window, &mudskipper_core::i18n::format("launcher.update.downloading", &[&release.version, &mb(done), &mb(total)]));
            }
        });
        match result {
            Ok(()) => {
                // (INSTALLING stays set: the launcher closes and starts the new one.)
                // SAFETY: a message to our window (gone: not delivered).
                unsafe { PostMessageW(window, super::window::UPDATE_READY, 0, 0) };
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "updates: not installed");
                set(Seen::Newer(release));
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
fn install(release: &Release, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    let me = std::env::current_exe().context("where this launcher is")?;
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
}
