//! What became of the card detile's pieces, counted in every build and said
//! with the session watch's line a minute (`crate::sessionwatch`). 2026-12-22.
//!
//! A piece that goes the card's way is counted as uploaded where it is
//! prepared, on a storage worker (`crate::mips::detile`). Its write, the
//! dispatch into the scratch output and the copy into the texture, is
//! recorded later, by the drain of the submission that takes it
//! (`Host::mips_send`). Nothing told the handles whether that happened, and
//! a release build said nothing of it (`crate::mips::add` and
//! `crate::rev3::add` count in diagnostic runs alone). These counts say, for
//! a long session, whether every piece counted was recorded, and what became
//! of one that was not:
//!
//! - left out of a drain, because the host texture it is for could not be
//!   made: the one way a piece stays counted with no write recorded;
//! - dropped with its read where the handle was released while the read was
//!   detiled: never queued, and never counted;
//! - declined before it was prepared, by reason: the CPU detiles it as
//!   before, which costs time and no bytes.
//!
//! The uploads the CPU detiled and the card copies of kept levels that a
//! drain leaves out for the same reason are counted beside them: the drain
//! treats the three alike.
//!
//! A count is one relaxed add where a piece is prepared, declined or
//! recorded. The line reads them once a minute and is not written while
//! every count is 0.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What is counted (module comment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Count {
    /// Prepared on a worker (`super::prepare`): counted as uploaded there.
    Prepared,
    /// Its dispatch and copy recorded on a drain's list.
    Recorded,
    /// Of those recorded, the ones in a group of several (`super::batch`).
    Grouped,
    /// Left out of a drain: its host texture could not be made.
    NoTexture,
    /// Prepared for a handle released before its pieces were queued.
    Released,
    /// Declined: larger than a scratch buffer.
    Oversize,
    /// Declined: no room in the scratch buffers.
    Busy,
    /// Declined: another worker was making a scratch buffer.
    Creating,
    /// Declined: a scratch buffer could not be made.
    NoScratch,
    /// Declined: no upload memory for its tiled bytes.
    NoUpload,
    /// Declined: the shader's stores would not fit its footprint.
    Bounds,
    /// Pieces the CPU detiled, left out of a drain: no host texture.
    CpuNoTexture,
    /// Kept levels' card copies left out of a drain: no host texture.
    CopyNoTexture,
}

const COUNTS: usize = Count::CopyNoTexture as usize + 1;

/// The reasons a piece is declined, as the line says them.
const DECLINED: [(Count, &str); 6] = [
    (Count::Busy, "no room in the scratch buffers"),
    (Count::Oversize, "larger than a scratch buffer"),
    (Count::Creating, "a scratch buffer being made"),
    (Count::NoScratch, "no scratch buffer could be made"),
    (Count::NoUpload, "no upload memory for the tiled bytes"),
    (Count::Bounds, "stores past the footprint"),
];

/// The counts since the start.
pub(crate) struct Tally([AtomicU64; COUNTS]);

impl Tally {
    pub(crate) const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; COUNTS])
    }

    pub(crate) fn add(&self, count: Count, n: u64) {
        self.0[count as usize].fetch_add(n, Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn get(&self, count: Count) -> u64 {
        self.0[count as usize].load(Relaxed)
    }

    fn read(&self) -> [u64; COUNTS] {
        std::array::from_fn(|i| self.0[i].load(Relaxed))
    }
}

static TALLY: Tally = Tally::new();

/// Counts `n` of `count`.
pub(crate) fn add(count: Count, n: u64) {
    TALLY.add(count, n);
}

/// The count of `count` since the start (the tests of what counts).
#[cfg(test)]
pub(crate) fn get(count: Count) -> u64 {
    TALLY.get(count)
}

/// The pieces prepared that no drain has taken yet, by the counts `c`: those
/// neither recorded, nor left out, nor dropped with their handle. Read with
/// no lock, so a piece on its way between two counts may be in it for a line.
fn waiting(c: &[u64; COUNTS]) -> u64 {
    let of = |count: Count| c[count as usize];
    of(Count::Prepared).saturating_sub(of(Count::Recorded) + of(Count::NoTexture) + of(Count::Released))
}

/// `now` with its change since `last`, where there is one.
fn said(last: u64, now: u64) -> String {
    if now == last { now.to_string() } else { format!("{now} ({:+})", now as i64 - last as i64) }
}

/// The line for the counts `now`, with their changes since `last`; none
/// while every count is 0.
fn line(last: &[u64; COUNTS], now: &[u64; COUNTS]) -> Option<String> {
    if now.iter().all(|&n| n == 0) {
        return None;
    }
    let of = |count: Count| said(last[count as usize], now[count as usize]);
    let declined: Vec<String> = DECLINED
        .iter()
        .filter(|(count, _)| now[*count as usize] != 0)
        .map(|(count, why)| format!("{why} {}", of(*count)))
        .collect();
    let declined = if declined.is_empty() { "none".to_owned() } else { declined.join(", ") };
    Some(format!(
        "session watch: card detile (CMAC_GPU_DETILE), pieces since the start with the change since the last line: prepared \
         and counted as uploaded {}, recorded by a drain {} (in groups {}), waiting for a drain {}; left out of a drain \
         because the host texture could not be made {} (expected 0: such a piece stays counted with nothing written), \
         dropped unqueued with a released handle {} (never counted); declined to the CPU's detile: {declined}; of the \
         other uploads, left out of a drain with no host texture: pieces the CPU detiled {}, kept levels' card copies {} \
         (expected 0)",
        of(Count::Prepared),
        of(Count::Recorded),
        of(Count::Grouped),
        said(waiting(last), waiting(now)),
        of(Count::NoTexture),
        of(Count::Released),
        of(Count::CpuNoTexture),
        of(Count::CopyNoTexture),
    ))
}

/// The line to write with the session watch's minute line ([`line`]), and
/// the counts it says kept for the next.
pub(crate) fn minute() -> Option<String> {
    static LAST: Mutex<[u64; COUNTS]> = Mutex::new([0; COUNTS]);
    let now = TALLY.read();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let line = line(&last, &now);
    *last = now;
    line
}

/// A drain left a write out because a host texture could not be made: said
/// once, at the first (the counts say how many; the line a minute repeats
/// them). `what`: the kind of write.
pub(crate) fn left_out(what: &str) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(
            "mips: a drain left out {what} because a host texture could not be made: the levels it brings stay counted \
             as uploaded with nothing written (said once; counted in the session watch's card detile line)"
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(of: &[(Count, u64)]) -> [u64; COUNTS] {
        let tally = Tally::new();
        for &(count, n) in of {
            tally.add(count, n);
        }
        tally.read()
    }

    #[test]
    fn nothing_is_said_while_nothing_was_counted() {
        assert_eq!(line(&[0; COUNTS], &[0; COUNTS]), None);
        // One count of any kind is enough for a line.
        for count in [Count::Prepared, Count::Busy, Count::CpuNoTexture, Count::CopyNoTexture] {
            assert!(line(&[0; COUNTS], &counts(&[(count, 1)])).is_some(), "{count:?}");
        }
    }

    #[test]
    fn every_piece_prepared_is_recorded_left_out_dropped_or_waiting() {
        let now = counts(&[
            (Count::Prepared, 100),
            (Count::Recorded, 90),
            (Count::Grouped, 40),
            (Count::NoTexture, 3),
            (Count::Released, 2),
        ]);
        assert_eq!(waiting(&now), 5);
        // Read between two counts of one piece: never below 0.
        assert_eq!(waiting(&counts(&[(Count::Prepared, 1), (Count::Recorded, 2)])), 0);
        let l = line(&[0; COUNTS], &now).expect("a line");
        assert!(l.contains("prepared and counted as uploaded 100 (+100), recorded by a drain 90 (+90) (in groups 40 (+40))"), "{l}");
        assert!(l.contains("waiting for a drain 5 (+5)"), "{l}");
        assert!(l.contains("the host texture could not be made 3 (+3) (expected 0"), "{l}");
        assert!(l.contains("dropped unqueued with a released handle 2 (+2)"), "{l}");
        assert!(l.contains("declined to the CPU's detile: none;"), "{l}");
        assert!(l.contains("pieces the CPU detiled 0, kept levels' card copies 0 (expected 0)"), "{l}");
    }

    #[test]
    fn a_line_says_the_change_since_the_last_and_the_reasons_that_counted() {
        let last = counts(&[(Count::Prepared, 10), (Count::Recorded, 10), (Count::Busy, 4)]);
        let now = counts(&[
            (Count::Prepared, 25),
            (Count::Recorded, 24),
            (Count::Busy, 4),
            (Count::Oversize, 2),
            (Count::Bounds, 1),
            (Count::CopyNoTexture, 6),
        ]);
        let l = line(&last, &now).expect("a line");
        assert!(l.contains("uploaded 25 (+15), recorded by a drain 24 (+14) (in groups 0), waiting for a drain 1 (+1)"), "{l}");
        assert!(
            l.contains(
                "declined to the CPU's detile: no room in the scratch buffers 4, larger than a scratch buffer 2 (+2), \
                 stores past the footprint 1 (+1);"
            ),
            "{l}"
        );
        assert!(l.contains("kept levels' card copies 6 (+6)"), "{l}");
        // Nothing changed: the counts alone.
        let l = line(&now, &now).expect("a line");
        assert!(l.contains("uploaded 25, recorded by a drain 24 (in groups 0), waiting for a drain 1;"), "{l}");
    }

    #[test]
    fn every_count_has_its_own_place() {
        let all = [
            Count::Prepared,
            Count::Recorded,
            Count::Grouped,
            Count::NoTexture,
            Count::Released,
            Count::Oversize,
            Count::Busy,
            Count::Creating,
            Count::NoScratch,
            Count::NoUpload,
            Count::Bounds,
            Count::CpuNoTexture,
            Count::CopyNoTexture,
        ];
        assert_eq!(all.len(), COUNTS);
        let tally = Tally::new();
        for (i, count) in all.into_iter().enumerate() {
            assert_eq!(count as usize, i);
            tally.add(count, i as u64 + 1);
        }
        assert_eq!(tally.read(), std::array::from_fn(|i| i as u64 + 1));
        // Every reason a piece is declined for is said by the line.
        for count in [Count::Oversize, Count::Busy, Count::Creating, Count::NoScratch, Count::NoUpload, Count::Bounds] {
            assert!(DECLINED.iter().any(|(c, _)| *c == count), "{count:?}");
        }
    }
}
