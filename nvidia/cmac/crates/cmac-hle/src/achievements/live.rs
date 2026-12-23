//! The rule at work in a running title (2026-12-22): what the title reports and the saves it
//! reads go in, the store is kept on the disk, and what the rule lets through is announced
//! (`crate::settings`' pop-up). A thread of its own looks once a second; the title's threads only
//! note what happened, under a lock held for a few comparisons.
//!
//! `achievements.txt` is written by [`super::noted_update`] as before, first and at once. So an
//! end of the process at any moment loses at most the date of an unlock: the store takes what it
//! does not know from that file as "complete before", which is never announced.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mudskipper_menu::achievements::{self as shared, Progress, Store};

use super::rule::{Judge, Step};

/// A read of at least this much of a save not written in this run is taken for a load each
/// time, not only the first: a profile blob the title looks at again is smaller (MY ESTIMATE).
const LOAD_SIZE: usize = 64 << 10;

/// How often the thread looks, and how often while an unlock waits to be announced.
const LOOK: Duration = Duration::from_secs(1);
const LOOK_SOON: Duration = Duration::from_millis(250);
/// After a write of the store failed, the next is tried this much later.
const TRY_AGAIN: Duration = Duration::from_secs(10);

/// What is said to the player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum News {
    /// This achievement was unlocked just now.
    Unlocked(u32),
    /// A quarter more of this one's steps is done.
    Step { id: u32, done: u32, steps: u32 },
}

struct Live {
    dir: PathBuf,
    judge: Judge,
    /// The saves' blobs written in this run, and the others read in it.
    written: HashSet<(PathBuf, String)>,
    read: HashSet<(PathBuf, String)>,
    /// The store changed since it was written; not before this time if a write failed.
    unsaved: bool,
    not_before: Option<Instant>,
    steps: Vec<Step>,
}

impl Live {
    fn new(dir: PathBuf, read: shared::Read) -> Self {
        // One made new, or from what was left of a damaged one, is written at once.
        let unsaved = read.from != shared::From::File && !read.keep_off;
        Self { dir, judge: Judge::new(read), written: HashSet::new(), read: HashSet::new(), unsaved, not_before: None, steps: Vec::new() }
    }

    fn report(&mut self, update: &Progress, now: Instant) {
        let out = self.judge.report(update, now);
        self.unsaved |= out.changed && !self.judge.keep_off();
        self.steps.extend(out.steps);
    }

    /// Whether this read was one that may bring another state (it closes the rule's gate).
    fn save_read(&mut self, dir: &Path, name: &str, size: usize, now: Instant) -> bool {
        let key = (dir.to_owned(), name.to_owned());
        if self.written.contains(&key) {
            return false;
        }
        let first = self.read.len() < 4096 && self.read.insert(key);
        let load = first || size >= LOAD_SIZE;
        if load {
            self.judge.save_read(now);
        }
        load
    }

    fn save_written(&mut self, dir: &Path, name: &str) {
        if self.written.len() < 4096 {
            self.written.insert((dir.to_owned(), name.to_owned()));
        }
    }

    /// One look: what to announce, and the store if it has to be written first.
    fn look(&mut self, world: bool, now: Instant, unix: u64) -> (Vec<News>, Option<Store>) {
        self.judge.world(world, now);
        if self.judge.look_over(now, unix) {
            tracing::info!(known = self.judge.store().seen.len(), "achievements: the first look is over; what unlocks from now on is announced");
            self.unsaved = true;
        }
        let unlocked = self.judge.settle(now, unix);
        self.unsaved |= !unlocked.is_empty();
        let steps = std::mem::take(&mut self.steps);
        let news = unlocked
            .into_iter()
            .map(News::Unlocked)
            .chain(steps.into_iter().map(|s| News::Step { id: s.id, done: s.done, steps: s.steps }))
            .collect();
        let due = self.unsaved && self.not_before.is_none_or(|t| now >= t);
        if due {
            self.unsaved = false;
            self.not_before = None;
        }
        (news, due.then(|| self.judge.store().clone()))
    }
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

fn live() -> MutexGuard<'static, Option<Live>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Does `f` with the rule, which is started at the first call of a run. None where nothing is
/// recorded (`CMAC_ACHIEVEMENTS=0`, or no title with a data folder).
fn with<T>(f: impl FnOnce(&mut Live) -> T) -> Option<T> {
    if !super::recording() {
        return None;
    }
    let mut held = live();
    if held.is_none() {
        let title = crate::runtime::title();
        if title.storage.as_os_str().is_empty() {
            return None;
        }
        let dir = title.achievements_file().parent()?.to_owned();
        let read = shared::read(&dir);
        let t = shared::totals(&read.store);
        tracing::info!(
            from = ?read.from, keep_off = read.keep_off, first_look = read.store.first_look.is_some(),
            complete = t.complete, started = t.started, "achievements: the store is read"
        );
        *held = Some(Live::new(dir, read));
        if let Err(e) = std::thread::Builder::new().name("cmac-achievements".into()).spawn(run) {
            tracing::warn!(%e, "achievements: no thread for them; recorded without pop-ups");
        }
    }
    held.as_mut().map(f)
}

/// The pop-ups `CMAC_ACHIEVEMENT_PREVIEW` asks for (2026-12-23): the numbers of achievements,
/// shown once each as if unlocked, [`PREVIEW_AFTER`] the world came. To see how they look and
/// sound: nothing is recorded, and what the player has stays as it is.
fn preview(asked: Option<&str>) -> Vec<News> {
    let known = |id: &u32| shared::entry(*id).is_some();
    asked.unwrap_or("").split(',').filter_map(|id| id.trim().parse().ok()).filter(known).take(PREVIEWS).map(News::Unlocked).collect()
}

/// The most of them, and how long the world shows first.
const PREVIEWS: usize = 5;
const PREVIEW_AFTER: Duration = Duration::from_secs(10);

fn run() {
    let mut samples = preview(std::env::var("CMAC_ACHIEVEMENT_PREVIEW").ok().as_deref());
    let mut world_since: Option<Instant> = None;
    loop {
        if !samples.is_empty() {
            if !cmac_gpu::overlay::toast_achievement::world_shown() {
                world_since = None;
            } else if world_since.get_or_insert_with(Instant::now).elapsed() >= PREVIEW_AFTER {
                tracing::info!(samples = samples.len(), "achievements: samples of the pop-up shown (CMAC_ACHIEVEMENT_PREVIEW); nothing is recorded");
                samples.drain(..).for_each(crate::settings::achievement_news);
            }
        }
        let (dir, news, store) = {
            let held = live();
            let wait = if held.as_ref().is_some_and(|l| l.judge.waits()) { LOOK_SOON } else { LOOK };
            let (mut held, _) = WAKE.wait_timeout(held, wait).unwrap_or_else(|e| e.into_inner());
            let Some(live) = held.as_mut() else { return };
            let (news, store) = live.look(cmac_gpu::overlay::toast_achievement::world_shown(), Instant::now(), shared::now());
            (live.dir.clone(), news, store)
        };
        // Written before it is shown: what was announced once is known as complete ever after.
        if let Some(store) = store
            && let Err(e) = shared::write(&dir, &store)
        {
            tracing::warn!(dir = %dir.display(), %e, "achievements: the store was not written; tried again later");
            if let Some(live) = live().as_mut() {
                live.unsaved = true;
                live.not_before = Some(Instant::now() + TRY_AGAIN);
            }
        }
        for n in news {
            tracing::info!(?n, "achievements: announced");
            crate::settings::achievement_news(n);
        }
    }
}

/// The title reported `update`: before `achievements.txt` is changed by it.
pub(super) fn report(update: &Progress) {
    with(|l| l.report(update, Instant::now()));
    WAKE.notify_one();
}

/// The title read these blobs of the save container in `dir`.
pub(crate) fn save_read(dir: &Path, blobs: &[(String, Vec<u8>)]) {
    let load = with(|l| blobs.iter().fold(false, |any, (name, data)| l.save_read(dir, name, data.len(), Instant::now()) || any));
    if load == Some(true) {
        tracing::debug!(blobs = blobs.len(), "achievements: a save was read; nothing is announced for a while");
    }
}

/// The title wrote (or deleted) these blobs of the save container in `dir`.
pub(crate) fn save_written<'a>(dir: &Path, names: impl Iterator<Item = &'a str>) {
    with(|l| names.for_each(|name| l.save_written(dir, name)));
}

/// The store as it stands, for the list in the F1 menu; none where nothing is recorded.
pub(crate) fn store() -> Option<Store> {
    with(|l| l.judge.store().clone())
}

#[cfg(test)]
mod tests {
    use super::super::rule::{HOLD, LOAD_QUIET, WORLD_QUIET};
    use super::*;
    use mudskipper_menu::achievements::{From, How, Read};

    const S: Duration = Duration::from_secs(1);

    fn new(store: Store, from: From, keep_off: bool) -> Live {
        Live::new(PathBuf::from("x"), Read { store, from, keep_off })
    }

    fn p(pairs: &[(u32, u8)]) -> Progress {
        pairs.iter().copied().collect()
    }

    /// A first run and the one after it, second by second: the player's four old ones are taken
    /// in silently, one unlocked in play is announced once, and the next run, which gets the
    /// whole state again after its load, says nothing.
    #[test]
    fn two_runs_announce_one_unlock_once() {
        let (dir, t0) = (Path::new("saves/slot"), Instant::now());
        let old = p(&[(1, 100), (37, 100), (41, 3), (47, 100)]);
        let mut l = new(Store::default(), From::Plain, false);
        let (mut news, mut kept) = (Vec::new(), Store::default());
        assert!(l.save_read(dir, "slot0", 4 << 20, t0));
        for n in 0..900u32 {
            let now = t0 + n * S;
            if n == 40 {
                l.report(&old, now);
            }
            if n % 180 == 100 {
                // An autosave, read back: no load.
                l.save_written(dir, "slot0");
                assert!(!l.save_read(dir, "slot0", 4 << 20, now));
            }
            if n == 700 {
                l.report(&p(&[(38, 100)]), now);
            }
            let (said, store) = l.look(n >= 45, now, 1_766_300_000 + u64::from(n));
            news.extend(said);
            kept = store.unwrap_or(kept);
        }
        assert_eq!(news, [News::Unlocked(38)]);
        assert_eq!(kept.of(38).how, How::Unlocked(1_766_300_702));
        assert_eq!((kept.of(1).how, kept.of(41).percent), (How::Before, 3));

        let mut l = new(Store::parse(&kept.text()).unwrap(), From::File, false);
        assert!(!l.unsaved, "a whole store is not written again for nothing");
        for n in 0..900u32 {
            let now = t0 + n * S;
            if n == 20 {
                assert!(l.save_read(dir, "slot0", 4 << 20, now));
            }
            if n == 30 || n == 500 {
                l.report(&p(&[(1, 100), (37, 100), (38, 100), (41, 3), (47, 100)]), now);
            }
            assert_eq!(l.look(n >= 45, now, 1), (vec![], None), "{n}");
        }
    }

    /// Another save loaded in play (a second slot, or one brought from another PC).
    #[test]
    fn another_save_brings_no_news() {
        let (dir, t0) = (Path::new("saves"), Instant::now());
        let mut l = new(Store { first_look: Some(1), ..Store::default() }, From::File, false);
        l.look(true, t0, 1);
        l.save_written(dir, "a");
        let now = t0 + WORLD_QUIET + LOAD_QUIET;
        assert!(!l.save_read(dir, "a", 1 << 20, now));
        assert!(l.save_read(dir, "b", 100, now), "never seen: it may be anyone's");
        assert!(!l.save_read(dir, "b", 100, now + S), "a small one looked at again is no load");
        assert!(l.save_read(dir, "b", 1 << 20, now + 2 * S));
        l.report(&p(&[(38, 100), (40, 100)]), now + 30 * S);
        assert_eq!(l.look(true, now + 40 * S, 1).0, []);
        // Long after it, the player's own.
        let now = now + 2 * S + LOAD_QUIET;
        l.report(&p(&[(43, 100)]), now);
        assert_eq!(l.look(true, now + HOLD, 1).0, [News::Unlocked(43)]);
    }

    #[test]
    fn a_store_to_keep_off_is_never_written() {
        let mut l = new(Store::default(), From::Plain, true);
        l.report(&p(&[(1, 100)]), Instant::now());
        assert_eq!(l.look(true, Instant::now() + 900 * S, 1), (vec![], None));
    }

    /// A failed write is tried again, not at every look.
    #[test]
    fn a_failed_write_is_tried_again_later() {
        let t0 = Instant::now();
        let mut l = new(Store::default(), From::Plain, false);
        assert!(l.look(false, t0, 1).1.is_some());
        l.unsaved = true;
        l.not_before = Some(t0 + TRY_AGAIN);
        assert!(l.look(false, t0 + S, 1).1.is_none());
        assert!(l.look(false, t0 + TRY_AGAIN, 1).1.is_some());
        assert!(l.look(false, t0 + TRY_AGAIN + S, 1).1.is_none());
    }

    #[test]
    fn a_preview_names_achievements_there_are() {
        assert_eq!(preview(Some("1, 38,x,9999")), [News::Unlocked(1), News::Unlocked(38)]);
        assert!(preview(None).is_empty() && preview(Some("")).is_empty());
    }

    /// The tests of the saves and of the title's requests run without a title: nothing starts.
    #[test]
    fn without_a_title_nothing_starts() {
        save_read(Path::new("x"), &[("a".into(), vec![1])]);
        save_written(Path::new("x"), ["a"].into_iter());
        report(&p(&[(1, 100)]));
        assert!(store().is_none());
    }
}
