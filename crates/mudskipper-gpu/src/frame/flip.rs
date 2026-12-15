//! Flip after the card (`MUD_FLIP_ON_CARD`; on by default since 2026-12-15,
//! `0` turns it off, `MUD_AB` can pick it; the decompile plan's R1.2, chapter
//! 8 P2, 2026-12-11). The user's drives of 2026-12-15 with host ray tracing:
//! the reflections' flicker and distortion went with it and came back without
//! it (the title wrote its next frame's ray tracing records over what our
//! card still traced), at about 1% of the frame time (20.31 against
//! 20.08 ms over 15 phases of 20 s).
//!
//! Before each `PresentX` the title's submit thread (title+0x2481e90) waits
//! for the flip of frame F-L: device +0x280 `WaitFrameEventX`, kind 2, with
//! that frame's token from its frame table (title+0x75de4b8); L is 2 or 3
//! (title+0xa94390c). On the console a frame has flipped only once the card
//! has finished it, so after that wait the title takes the frame's per-frame
//! buffers (the parity block, the `% 3` records, ray tracing instance
//! buffers) for the next one, in place. Our flip events are a clock
//! ([`super`]): they say nothing of the card, so the title could write over
//! what our card still reads, and ran ahead of it by more frames than the
//! console lets it.
//!
//! With the switch a flip wait for token T first waits until our card has run
//! the present that carried T:
//!
//! - the title's present notes the token it carries (its first plane's,
//!   [`title_presents`]; the frame begun last where it has none);
//! - our present of that frame notes the host fence's value once its copy has
//!   run ([`line_showed`]; a copy that was waited for notes none). Only the
//!   title's frame counts: the in-between frames of our frame generation do
//!   not;
//! - the wait waits for that value, at most `MUD_FLIP_ON_CARD_MS` (100 by
//!   default, 1 to 1000) and never longer than the title asked. A later
//!   present of ours stands for an earlier one (the card runs them in order).
//!
//! The clock's tick is waited for after it, as before: the frame interval
//! still paces. A token no present carried is not waited for.
//!
//! Every 5 s a line (`flip after the card`): the flip waits, those that waited
//! for the card and how long, the time-outs and the tokens no present carried.
//! After [`IN_A_ROW_MOST`] time-outs in a row the wait stops for the rest of
//! the run (said once): a line that cannot run the present before the title's
//! next one would otherwise cost the limit every frame.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

/// What the switch says: on or off for the run, or `MUD_AB`'s bit.
fn bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| {
        let bit = match crate::ab::bit("MUD_FLIP_ON_CARD") {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on_unless_off(std::env::var("MUD_FLIP_ON_CARD").ok().as_deref())),
        };
        if bit != Ok(false) {
            tracing::info!(
                limit_ms = limit().as_millis() as u64,
                ab = bit.is_err(),
                "flip after the card (MUD_FLIP_ON_CARD): the title's flip wait for a frame waits for our card to have run that frame's present"
            );
        }
        bit
    })
}

/// Whether presents are noted: the switch is on, or `MUD_AB` may turn it on.
/// (One load when off.)
pub(crate) fn armed() -> bool {
    !matches!(bit(), Ok(false))
}

/// Whether a flip wait waits for the card now.
fn on() -> bool {
    match bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// The longest a flip waits for the card (`MUD_FLIP_ON_CARD_MS`).
fn limit() -> Duration {
    static MS: OnceLock<u64> = OnceLock::new();
    Duration::from_millis(*MS.get_or_init(|| parse_limit(std::env::var("MUD_FLIP_ON_CARD_MS").ok().as_deref())))
}

/// Milliseconds from 1 to 1000; 100 when unset or not that.
fn parse_limit(spec: Option<&str>) -> u64 {
    spec.and_then(|s| s.trim().parse::<u64>().ok()).filter(|ms| (1..=1000).contains(ms)).unwrap_or(100)
}

/// Presents kept in each part of the [`Book`].
const KEPT: usize = 32;

/// The presents lately: the title's with their tokens, and ours of them with
/// what the card has to reach once each has run. `C` is that (the host fence
/// and its value; a plain value in the tests).
struct Book<C> {
    /// The title's presents, oldest first: the token it carried, its number.
    titles: VecDeque<(u64, u64)>,
    /// Our presents of them, oldest first: the title's present's number, and
    /// what the card reaches once its copy has run (`None`: it has run).
    shown: VecDeque<(u64, Option<C>)>,
}

impl<C: Clone> Book<C> {
    const fn new() -> Self {
        Self { titles: VecDeque::new(), shown: VecDeque::new() }
    }

    fn title_presents(&mut self, token: u64, present: u64) {
        self.titles.push_back((token, present));
        while self.titles.len() > KEPT {
            self.titles.pop_front();
        }
    }

    fn line_showed(&mut self, present: u64, card: Option<C>) {
        self.shown.push_back((present, card));
        while self.shown.len() > KEPT {
            self.shown.pop_front();
        }
    }

    /// The title's present that carried `token`, or else the first one that
    /// carried a later token; `None`: none has yet.
    fn present_of(&self, token: u64) -> Option<u64> {
        if let Some(&(_, present)) = self.titles.iter().rev().find(|&&(t, _)| t == token) {
            return Some(present);
        }
        self.titles.iter().filter(|&&(t, _)| t > token).map(|&(_, p)| p).min()
    }

    /// Our present of the title's `present` or of a later one (the card runs
    /// them in order), and what the card reaches once it has run; `None`: not
    /// shown yet.
    fn shown(&self, present: u64) -> Option<Option<C>> {
        self.shown.iter().find(|(p, _)| *p >= present).map(|(_, card)| card.clone())
    }
}

/// How a flip wait for the card ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waited {
    /// No present carried the token: not waited for.
    Unknown,
    /// The card has run the present.
    Ran,
    /// The limit came first.
    TimedOut,
}

/// The [`Book`] and its waiters.
struct Flips<C> {
    book: Mutex<Book<C>>,
    moved: Condvar,
}

impl<C: Clone> Flips<C> {
    const fn new() -> Self {
        Self { book: Mutex::new(Book::new()), moved: Condvar::new() }
    }

    fn book(&self) -> MutexGuard<'_, Book<C>> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn title_presents(&self, token: u64, present: u64) {
        self.book().title_presents(token, present);
    }

    fn line_showed(&self, present: u64, card: Option<C>) {
        self.book().line_showed(present, card);
        self.moved.notify_all();
    }

    /// Waits at most `limit` until our card has run the present that carried
    /// `token`: until our present of it (or of a later one) is noted, and then
    /// `card` (what the card reaches, the time left), which says whether the
    /// card reached it in that time.
    fn wait(&self, token: u64, limit: Duration, card: impl FnOnce(&C, Duration) -> bool) -> Waited {
        let until = Instant::now() + limit;
        let mut book = self.book();
        let Some(present) = book.present_of(token) else {
            return Waited::Unknown;
        };
        let reaches = loop {
            if let Some(reaches) = book.shown(present) {
                break reaches;
            }
            let now = Instant::now();
            if now >= until {
                return Waited::TimedOut;
            }
            book = self.moved.wait_timeout(book, until - now).unwrap_or_else(PoisonError::into_inner).0;
        };
        drop(book);
        let Some(reaches) = reaches else {
            return Waited::Ran;
        };
        if card(&reaches, until.saturating_duration_since(Instant::now())) {
            Waited::Ran
        } else {
            Waited::TimedOut
        }
    }
}

/// The host fence and the value it reaches once a present's copy has run.
#[derive(Clone)]
struct Card(ID3D12Fence, u64);
// SAFETY: D3D12 fences are free-threaded.
unsafe impl Send for Card {}

static FLIPS: Flips<Card> = Flips::new();

/// Whether presents are noted: [`armed`], or `MUD_PRESENT_EARLY` is (its
/// guard asks [`card_ran`]; 2026-12-14). (A load or two when off.)
pub(crate) fn noting() -> bool {
    armed() || crate::queue::present_early_armed()
}

/// `MUD_PRESENT_EARLY`'s guard (2026-12-14): whether our card has run our
/// present of the title's present `present`, or of a later one (the card
/// runs them in order), without waiting; `None`: not known (nothing noted,
/// or our present of it not noted).
pub(crate) fn card_ran(present: u64) -> Option<bool> {
    if !noting() {
        return None;
    }
    let reaches = FLIPS.book().shown(present)?;
    Some(match reaches {
        None => true,
        // SAFETY: a live fence (u64::MAX: the device is lost; nothing to wait for).
        Some(Card(fence, value)) => (unsafe { fence.GetCompletedValue() }) >= value,
    })
}

/// The title presents frame number `present` (`crate::queue`), carrying
/// `token` (its first plane's; `None`: it has no plane).
pub(crate) fn title_presents(token: Option<u64>, present: u64) {
    if !noting() {
        return;
    }
    let begun = super::current();
    // A token our origin waits handed out lately; else the frame begun last
    // (the submit thread begins a frame and presents it, in that order).
    let token = match token {
        Some(t) if t != 0 && t <= begun && begun - t < 16 => {
            COUNTS[if t == begun { PLANE_LAST } else { PLANE_EARLIER }].fetch_add(1, Relaxed);
            t
        }
        _ => {
            COUNTS[PLANE_NONE].fetch_add(1, Relaxed);
            begun
        }
    };
    FLIPS.title_presents(token, present);
}

/// Our present of the title's present numbered `present` is sent: the card
/// has run its copy once `card`'s fence reaches its value (`None`: it has
/// run). Our in-between frames are left out.
pub(crate) fn line_showed(present: u64, card: Option<(&ID3D12Fence, u64)>) {
    if !noting() || crate::host::multi::showing_between().is_some() {
        return;
    }
    FLIPS.line_showed(present, card.map(|(fence, value)| Card(fence.clone(), value)));
}

/// Whether the card reaches `card` within `within`.
fn card_reached(card: &Card, within: Duration) -> bool {
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    thread_local! {
        /// This thread's event for the fence (made once, kept).
        static EVENT: Option<windows::Win32::Foundation::HANDLE> =
            // SAFETY: a plain auto-reset event of our own.
            unsafe { CreateEventW(None, false, false, None) }.ok();
    }
    let Card(fence, value) = card;
    let until = Instant::now() + within;
    loop {
        // SAFETY: a live fence (u64::MAX: the device is lost; nothing to wait for).
        if unsafe { fence.GetCompletedValue() } >= *value {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let Some(event) = EVENT.with(|e| *e) else {
            std::thread::sleep(left.min(Duration::from_micros(500)));
            continue;
        };
        // An event set by an earlier wait's value only makes one more look.
        // SAFETY: a live fence and this thread's event.
        unsafe {
            if fence.SetEventOnCompletion(*value, event).is_err() {
                std::thread::sleep(left.min(Duration::from_micros(500)));
                continue;
            }
            WaitForSingleObject(event, (left.as_micros() as u64).div_ceil(1000).max(1) as u32);
        }
    }
}

/// Time-outs in a row after which the wait stops for the run.
const IN_A_ROW_MOST: u64 = 30;
static IN_A_ROW: AtomicU64 = AtomicU64::new(0);
static STOPPED: AtomicBool = AtomicBool::new(false);

/// The title waits for the flip of the frame whose token `token` points at,
/// for at most `timeout_ms`: first for our card to have run that frame's
/// present, while the switch is on. On the title's submit thread.
pub(crate) fn before_flip(token: *const u64, timeout_ms: u32) {
    if !armed() || !on() || token.is_null() || timeout_ms == 0 || STOPPED.load(Relaxed) {
        return;
    }
    // SAFETY: the title passes its token, checked non-null.
    let token = unsafe { token.read_unaligned() };
    let limit = limit().min(Duration::from_millis(u64::from(timeout_ms)));
    let _called = crate::timeline::span("the title's flip wait for our card");
    let began = Instant::now();
    let waited = FLIPS.wait(token, limit, card_reached);
    let took = began.elapsed().as_micros() as u64;
    COUNTS[FLIP_WAITS].fetch_add(1, Relaxed);
    match waited {
        Waited::Unknown => {
            COUNTS[UNKNOWN].fetch_add(1, Relaxed);
            IN_A_ROW.store(0, Relaxed);
        }
        Waited::Ran => {
            IN_A_ROW.store(0, Relaxed);
            if took >= 50 {
                COUNTS[HELD].fetch_add(1, Relaxed);
                COUNTS[HELD_US].fetch_add(took, Relaxed);
                COUNTS[LONGEST_US].fetch_max(took, Relaxed);
            }
        }
        Waited::TimedOut => {
            COUNTS[TIMED_OUT].fetch_add(1, Relaxed);
            COUNTS[HELD_US].fetch_add(took, Relaxed);
            COUNTS[LONGEST_US].fetch_max(took, Relaxed);
            if IN_A_ROW.fetch_add(1, Relaxed) + 1 >= IN_A_ROW_MOST && !STOPPED.swap(true, Relaxed) {
                tracing::warn!(
                    in_a_row = IN_A_ROW_MOST,
                    limit_ms = limit.as_millis() as u64,
                    "flip after the card (MUD_FLIP_ON_CARD): that many flip waits in a row timed out; the flip waits no longer wait for the card in this run"
                );
            }
        }
    }
    line_due();
}

/// The counts since the last line, by these indices.
const FLIP_WAITS: usize = 0;
const HELD: usize = 1;
const HELD_US: usize = 2;
const LONGEST_US: usize = 3;
const TIMED_OUT: usize = 4;
const UNKNOWN: usize = 5;
const PLANE_LAST: usize = 6;
const PLANE_EARLIER: usize = 7;
const PLANE_NONE: usize = 8;
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// A line every 5 s, by the thread that finds it due.
fn line_due() {
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms().max(1);
    let last = LAST_MS.load(Relaxed);
    if last == 0 {
        let _ = LAST_MS.compare_exchange(0, now, Relaxed, Relaxed);
        return;
    }
    if now < last + 5000 || LAST_MS.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let [waits, held, held_us, longest_us, timed_out, unknown, plane_last, plane_earlier, plane_none] =
        std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    tracing::info!(
        waits,
        held,
        mean_held_ms = format_args!("{:.2}", held_us as f64 / 1e3 / (held + timed_out).max(1) as f64),
        longest_ms = format_args!("{:.1}", longest_us as f64 / 1e3),
        timed_out,
        limit_ms = limit().as_millis() as u64,
        unknown,
        tokens = format_args!("{plane_last} the frame begun last, {plane_earlier} an earlier one, {plane_none} none (the frame begun last taken)"),
        stopped = STOPPED.load(Relaxed),
        "flip after the card (MUD_FLIP_ON_CARD): in 5 s, the title's flip waits, those held for our card (and how long), timed out, and for a token no present carried; the tokens the title's presents carried"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;

    /// A fake card: a value that moves, and a wait for it that looks every
    /// 100 us.
    fn reached(fence: &AtomicU64) -> impl Fn(&u64, Duration) -> bool + '_ {
        move |value, within| {
            let until = Instant::now() + within;
            loop {
                if fence.load(Relaxed) >= *value {
                    return true;
                }
                if Instant::now() >= until {
                    return false;
                }
                std::thread::sleep(Duration::from_micros(100));
            }
        }
    }

    #[test]
    fn the_limit_reads_milliseconds() {
        assert_eq!(parse_limit(None), 100);
        assert_eq!(parse_limit(Some(" 40 ")), 40);
        assert_eq!(parse_limit(Some("0")), 100);
        assert_eq!(parse_limit(Some("1001")), 100);
        assert_eq!(parse_limit(Some("soon")), 100);
    }

    #[test]
    fn tokens_find_their_present_or_the_next() {
        let mut book = Book::<u64>::new();
        assert_eq!(book.present_of(1), None);
        book.title_presents(10, 100);
        book.title_presents(12, 101);
        assert_eq!(book.present_of(10), Some(100));
        assert_eq!(book.present_of(11), Some(101), "a token no present carried: the next");
        assert_eq!(book.present_of(13), None, "not presented yet");
        for i in 0..KEPT as u64 * 2 {
            book.title_presents(20 + i, 200 + i);
        }
        assert_eq!(book.titles.len(), KEPT);
        // Ours: a later present stands for an earlier one.
        assert_eq!(book.shown(5), None);
        book.line_showed(7, Some(70));
        book.line_showed(9, None);
        assert_eq!(book.shown(5), Some(Some(70)));
        assert_eq!(book.shown(8), Some(None));
        assert_eq!(book.shown(10), None);
    }

    #[test]
    fn a_token_no_present_carried_is_not_waited_for() {
        let flips = Flips::<u64>::new();
        let began = Instant::now();
        assert_eq!(flips.wait(3, Duration::from_secs(5), |_, _| unreachable!()), Waited::Unknown);
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    /// The title's flip wait on one thread, our line and our card on another.
    #[test]
    fn a_flip_waits_for_our_present_and_then_the_card() {
        let flips = Arc::new(Flips::<u64>::new());
        let fence = Arc::new(AtomicU64::new(0));
        flips.title_presents(1, 1);
        flips.title_presents(2, 2);
        let line = {
            let (flips, fence) = (flips.clone(), fence.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                // Our present of the title's first: its copy reaches 5.
                flips.line_showed(1, Some(5));
                std::thread::sleep(Duration::from_millis(30));
                fence.store(5, Relaxed);
            })
        };
        let began = Instant::now();
        assert_eq!(flips.wait(1, Duration::from_secs(10), reached(&fence)), Waited::Ran);
        let took = began.elapsed();
        assert!(took >= Duration::from_millis(50), "{took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
        line.join().unwrap();
        // Done already: at once.
        let began = Instant::now();
        assert_eq!(flips.wait(1, Duration::from_secs(10), reached(&fence)), Waited::Ran);
        assert!(began.elapsed() < Duration::from_secs(1));
        // A present of ours whose copy was waited for: nothing to wait for.
        flips.line_showed(2, None);
        assert_eq!(flips.wait(2, Duration::from_secs(10), |_, _| unreachable!()), Waited::Ran);
    }

    #[test]
    fn a_card_that_never_gets_there_times_out() {
        let flips = Flips::<u64>::new();
        let fence = AtomicU64::new(0);
        flips.title_presents(4, 4);
        // Not shown by our line at all.
        let began = Instant::now();
        assert_eq!(flips.wait(4, Duration::from_millis(20), reached(&fence)), Waited::TimedOut);
        assert!(began.elapsed() >= Duration::from_millis(20));
        // Shown, the card never there.
        flips.line_showed(4, Some(9));
        let began = Instant::now();
        assert_eq!(flips.wait(4, Duration::from_millis(20), reached(&fence)), Waited::TimedOut);
        assert!(began.elapsed() >= Duration::from_millis(15));
    }

    #[test]
    fn on_by_default() {
        if std::env::var_os("MUD_FLIP_ON_CARD").is_none() && std::env::var_os("MUD_AB").is_none() {
            assert!(armed() && on(), "on unless MUD_FLIP_ON_CARD=0 (2026-12-15)");
        }
    }

    #[test]
    fn off_when_turned_off() {
        if std::env::var("MUD_FLIP_ON_CARD").is_ok_and(|v| v.trim() == "0") && std::env::var_os("MUD_AB").is_none() {
            assert!(!armed());
            // Nothing waited for; presents noted only for `MUD_PRESENT_EARLY`'s
            // guard (`auto` on by default since 2026-12-14), else nothing noted.
            title_presents(Some(1), 1);
            assert_eq!(!FLIPS.book().titles.is_empty(), noting());
            if std::env::var_os("MUD_PRESENT_EARLY").is_none() {
                assert!(noting(), "noted for the early release's guard by default");
            }
            let token = 1u64;
            let began = Instant::now();
            before_flip(&token, u32::MAX);
            assert!(began.elapsed() < Duration::from_secs(1));
        }
    }
}
