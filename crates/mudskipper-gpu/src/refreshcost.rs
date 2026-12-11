//! What the refreshes a submission makes cost, for the recording's frame and
//! HITCH lines (always counted: two clock reads a refresh, one more a
//! `VirtualProtect` or a wait made inside one).
//!
//! The frame line's "of them refreshes" is their wall time on the submitting
//! thread (up to 77 ms in walk W1 of 2026-12-10, with faults of our own code
//! of 8 ms each beside them). Said here, as the threads' sum: texture
//! refreshes against those of title buffers' copies and of windows outside
//! buffers, with the bytes they read; inside them, the time in
//! `VirtualProtect`, in guarding the other views of a block (`cover`),
//! waiting for blocks' claims, and in faults of our guards; and the largest
//! single refresh, its kind and size.

use std::cell::Cell;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

/// What a refresh brings up to date.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    /// A texture's staging copy (`crate::texture::Staging::refresh`).
    Texture,
    /// A title buffer's copy (`crate::shadow::Shadow::update`).
    Buffer,
    /// A window of title memory outside buffers (the same).
    Window,
}

const KINDS: usize = 3;
const NAMES: [(&str, &str); KINDS] = [("textures", "a texture"), ("buffers", "a buffer's copy"), ("windows", "a window")];

/// What a refresh's time went to inside it ([`add`], [`span`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Inside {
    /// `VirtualProtect` making blocks read-only again (and, at once, back
    /// when they are not ours to guard).
    Protect,
    /// Guarding the other views of a block's physical pages (`cover`; its
    /// `VirtualProtect` calls are in [`Inside::Protect`] too).
    Cover,
    /// Waiting for a block's claim, held by another thread changing its
    /// protection.
    Claims,
}

/// [`so_far`]'s places: by [`Kind`], refreshes, ns and bytes read; then ns
/// in `VirtualProtect` and its calls; ns in `cover`; ns waiting for claims;
/// faults of our guards inside refreshes and their ns, and of them those
/// that mapped a page of the runtime's table and their ns; texture
/// refreshes not made for a submission (workers' reads ahead) and their ns.
pub(crate) const COUNTS: usize = 3 * KINDS + 10;
const PROTECT: usize = 3 * KINDS;
const COVER: usize = PROTECT + 2;
const CLAIMS: usize = COVER + 1;
const FAULTS: usize = CLAIMS + 1;
const ELSEWHERE: usize = FAULTS + 4;

static SO_FAR: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// The largest refresh since each consumer last took it ([`take_largest`]):
/// microseconds, KiB and kind packed so that the longest is the largest
/// number ([`pack`]).
static LARGEST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`take_largest`]'s consumers: the frame lines and the samples (four a
/// second) that the HITCH lines are made from.
pub(crate) const FOR_FRAMES: usize = 0;
pub(crate) const FOR_SAMPLES: usize = 1;

thread_local! {
    /// Texture refreshes on this thread are a submission's ([`at_submission`]).
    static MARKED: Cell<bool> = const { Cell::new(false) };
    /// This thread is inside a submission's refresh ([`inside`]).
    static IN: Cell<bool> = const { Cell::new(false) };
}

/// `f`, whose texture refreshes on this thread are a submission's.
pub(crate) fn at_submission<R>(f: impl FnOnce() -> R) -> R {
    let was = MARKED.replace(true);
    let _back = Restore(&MARKED, was);
    f()
}

/// Puts a flag back as it was, panic or not.
struct Restore(&'static std::thread::LocalKey<Cell<bool>>, bool);

impl Drop for Restore {
    fn drop(&mut self) {
        let was = self.1;
        self.0.with(|c| c.set(was));
    }
}

/// A submission's refresh of a title buffer's copy or a window: `f`, which
/// gives the bytes it read, timed and counted.
pub(crate) fn refresh(kind: Kind, f: impl FnOnce() -> usize) -> usize {
    timed(kind, f)
}

/// A texture's refresh (`crate::texture::Staging::refresh`): `f`, which
/// gives the bytes it read; counted as a submission's if made inside
/// [`at_submission`], apart otherwise.
pub(crate) fn texture(f: impl FnOnce() -> usize) -> usize {
    if MARKED.get() {
        return timed(Kind::Texture, f);
    }
    let began = Instant::now();
    let read = f();
    SO_FAR[ELSEWHERE].fetch_add(1, Relaxed);
    SO_FAR[ELSEWHERE + 1].fetch_add(ns(began.elapsed()), Relaxed);
    read
}

fn timed(kind: Kind, f: impl FnOnce() -> usize) -> usize {
    // (One inside another counts once, as the outer.)
    if IN.get() {
        return f();
    }
    IN.set(true);
    let _back = Restore(&IN, false);
    let began = Instant::now();
    let read = f();
    let took = began.elapsed();
    let at = 3 * kind as usize;
    SO_FAR[at].fetch_add(1, Relaxed);
    SO_FAR[at + 1].fetch_add(ns(took), Relaxed);
    SO_FAR[at + 2].fetch_add(read as u64, Relaxed);
    let packed = pack(took, read, kind);
    if packed >> 32 != 0 {
        for slot in &LARGEST {
            slot.fetch_max(packed, Relaxed);
        }
    }
    read
}

fn ns(took: Duration) -> u64 {
    took.as_nanos().min(u128::from(u64::MAX)) as u64
}

/// Microseconds (32 bits), KiB (30 bits) and kind (2 bits), in that order.
fn pack(took: Duration, bytes: usize, kind: Kind) -> u64 {
    let us = took.as_micros().min(u128::from(u32::MAX)) as u64;
    let kib = (bytes as u64).div_ceil(1024).min((1 << 30) - 1);
    us << 32 | kib << 2 | kind as u64
}

/// [`pack`]'s parts: milliseconds, MB and kind; `None` for nothing.
fn unpack(packed: u64) -> Option<(f64, f64, Kind)> {
    if packed == 0 {
        return None;
    }
    let kind = match packed & 3 {
        0 => Kind::Texture,
        1 => Kind::Buffer,
        _ => Kind::Window,
    };
    Some(((packed >> 32) as f64 / 1e3, ((packed >> 2) & ((1 << 30) - 1)) as f64 / 1024.0, kind))
}

/// This thread took `took` for `what`: counted if inside a submission's
/// refresh.
pub(crate) fn add(what: Inside, took: Duration) {
    if !IN.get() {
        return;
    }
    let at = match what {
        Inside::Protect => {
            SO_FAR[PROTECT + 1].fetch_add(1, Relaxed);
            PROTECT
        }
        Inside::Cover => COVER,
        Inside::Claims => CLAIMS,
    };
    SO_FAR[at].fetch_add(ns(took), Relaxed);
}

/// [`add`] of the time until what this returns is dropped (a clock read
/// only inside a submission's refresh).
pub(crate) fn span(what: Inside) -> Span {
    Span(IN.get().then(|| (what, Instant::now())))
}

/// [`span`]'s timing.
pub(crate) struct Span(Option<(Inside, Instant)>);

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((what, since)) = self.0 {
            add(what, since.elapsed());
        }
    }
}

/// A fault of our guards on this thread took `ns` (`mapped`: it mapped a
/// page the runtime's table shows): counted if inside a submission's
/// refresh.
pub(crate) fn fault(ns: u64, mapped: bool) {
    if !IN.get() {
        return;
    }
    SO_FAR[FAULTS].fetch_add(1, Relaxed);
    SO_FAR[FAULTS + 1].fetch_add(ns, Relaxed);
    if mapped {
        SO_FAR[FAULTS + 2].fetch_add(1, Relaxed);
        SO_FAR[FAULTS + 3].fetch_add(ns, Relaxed);
    }
}

/// The counts since the start ([`COUNTS`]).
pub(crate) fn so_far() -> [u64; COUNTS] {
    SO_FAR.each_ref().map(|n| n.load(Relaxed))
}

/// The largest refresh since `consumer` ([`FOR_FRAMES`], [`FOR_SAMPLES`])
/// last took it, packed for [`text`].
pub(crate) fn take_largest(consumer: usize) -> u64 {
    LARGEST[consumer].swap(0, Relaxed)
}

/// A change of [`so_far`] and the largest refresh in it as text, from
/// `least_ms` of refreshes (threads' sum); `None` below.
pub(crate) fn text(d: &[u64; COUNTS], largest: u64, least_ms: f64) -> Option<String> {
    let ms = |ns: u64| ns as f64 / 1e6;
    let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
    let total: u64 = (0..KINDS).map(|k| d[3 * k + 1]).sum();
    if ms(total) < least_ms {
        return None;
    }
    let kinds: Vec<String> = (0..KINDS)
        .filter(|&k| d[3 * k] > 0)
        .map(|k| format!("{} {} ({:.1} ms, {:.1} MB)", NAMES[k].0, d[3 * k], ms(d[3 * k + 1]), mb(d[3 * k + 2])))
        .collect();
    let mut said = format!(
        "refreshes' threads {:.1} ms: {}; in them VirtualProtect {:.1} ms ({}), other views guarded {:.1} ms, blocks' claims {:.1} ms, \
         faults {} ({:.1} ms; mapping streamed pages {}, {:.1} ms)",
        ms(total),
        kinds.join(", "),
        ms(d[PROTECT]),
        d[PROTECT + 1],
        ms(d[COVER]),
        ms(d[CLAIMS]),
        d[FAULTS],
        ms(d[FAULTS + 1]),
        d[FAULTS + 2],
        ms(d[FAULTS + 3]),
    );
    if let Some((ms, mb, kind)) = unpack(largest) {
        said.push_str(&format!("; the largest {} of {mb:.1} MB in {ms:.1} ms", NAMES[kind as usize].1));
    }
    if d[ELSEWHERE] > 0 {
        said.push_str(&format!("; textures refreshed beside, not for a submission, {} ({:.1} ms)", d[ELSEWHERE], ms(d[ELSEWHERE + 1])));
    }
    Some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refresh is counted by kind, once however nested, with what was
    /// waited for inside it (and nothing outside it); a texture's only as a
    /// submission's when marked so; the largest goes to each consumer once.
    #[test]
    fn refreshes_say_what_their_time_went_to() {
        let before = so_far();
        let read = refresh(Kind::Window, || {
            add(Inside::Protect, Duration::from_millis(2));
            drop(span(Inside::Cover));
            fault(3_000_000, true);
            // Nested: counted as the outer.
            refresh(Kind::Buffer, || 7) + 4096
        });
        assert_eq!(read, 4096 + 7);
        add(Inside::Claims, Duration::from_millis(5));
        assert!(!IN.get());
        texture(|| 10);
        at_submission(|| texture(|| 20));
        let d: Vec<u64> = so_far().iter().zip(before).map(|(now, was)| now - was).collect();
        // (Other tests count beside this one: at least these.)
        assert!(d[3 * Kind::Window as usize] >= 1 && d[3 * Kind::Window as usize + 2] >= 4096 + 7);
        assert!(d[3 * Kind::Texture as usize] >= 1 && d[ELSEWHERE] >= 1);
        assert!(d[PROTECT] >= 2_000_000 && d[PROTECT + 1] >= 1 && d[FAULTS + 2] >= 1);

        let mut d = [0u64; COUNTS];
        (d[0], d[1], d[2]) = (12, 20_100_000, 3 << 20);
        (d[6], d[7], d[8]) = (3, 40_200_000, 30 << 20);
        (d[PROTECT], d[PROTECT + 1]) = (30_000_000, 1_200);
        d[COVER] = 2_000_000;
        (d[FAULTS], d[FAULTS + 1], d[FAULTS + 2], d[FAULTS + 3]) = (11, 88_400_000, 11, 88_400_000);
        let largest = pack(Duration::from_micros(45_200), 30 << 20, Kind::Window);
        assert_eq!(
            text(&d, largest, 1.0).as_deref(),
            Some(
                "refreshes' threads 60.3 ms: textures 12 (20.1 ms, 3.0 MB), windows 3 (40.2 ms, 30.0 MB); in them VirtualProtect 30.0 ms \
                 (1200), other views guarded 2.0 ms, blocks' claims 0.0 ms, faults 11 (88.4 ms; mapping streamed pages 11, 88.4 ms); the \
                 largest a window of 30.0 MB in 45.2 ms"
            )
        );
        assert_eq!(text(&[0; COUNTS], 0, 0.1), None);
    }
}
