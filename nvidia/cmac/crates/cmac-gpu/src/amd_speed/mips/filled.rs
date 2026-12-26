//! **sc-streaming-07 (2026-12-26): the filled-levels watch with fewer memory looks.** A placed
//! texture whose read found blocks of its finer levels not there is shown from its first level
//! with all bytes there (`CMAC_FILLED_LEVELS`, `crate::texevents` `complete_from`), and every
//! 8 frames the drain looks at up to 256 such entries again (`texevents` `filled_watch`) [read
//! in code]. Today each look walks the levels from the held one up (`complete_from`), and each
//! level's test asks every 64 KiB block of its pieces (`crate::texture::mapped_bytes`), going on
//! past the first missing block, where a block not in the working set costs a guarded read
//! (`crate::host::read_into`) [read in code]. In the common case, nothing new arrived, every
//! level below the one the views start at fails, and each of them pays the full walk.
//!
//! Why fewer looks give the same answers [read in code, `texevents::runs`,
//! `cmac_formats::texture::Layout::bytes_from`]: where a layout has pieces per level (every
//! layout but a thick, 3D or multisampled one with more than one slice), the pieces of level
//! `l + 1` lie inside those of level `l` (each slice holds the smaller levels first, so a level's
//! pieces are each slice's prefix up to that level's end; level 0 is the whole texture). So "all
//! bytes there from level `l`" holds for `l + 1` too whenever it holds for `l`: the answer is
//! monotone in the level. Then:
//! - the watch only asks whether the first complete level is below `present` (`retry_needed`),
//!   which is one test of level `present - 1` (or of the last level for `NONE_THERE`);
//! - the read's exact first complete level is a binary search (about 4 tests in place of up to
//!   14);
//! - a level's test stops at its first missing block ([`mapped_all`]): the same blocks are asked
//!   the same way, so "all there" is the same answer as `mapped_bytes(..) >= len`.
//!
//! Where a layout has no pieces per level (all or nothing) the old walk runs, on or off. One
//! caveat [read in code]: level 0's piece is the whole texture, a later level's pieces start at
//! each slice; where a slice does not start on 64 KiB, the block holding a slice's start is asked
//! at another 4 KiB page. Only a 64 KiB block resident in part (the title maps whole 64 KiB
//! blocks, `mapped_bytes`'s comment) could answer differently, and only at level 0 of an array.
//!
//! Switch `CMAC_AMD_FILLED_FAST` (AMD cards only, off by default, off until proven). Counter
//! (`CMAC_AMD_W0_COUNTERS` on an AMD card, flown first): the watch passes' entries, level tests
//! ("probes"), blocks asked and microseconds, said once a minute as fields on the session
//! watch's flicker line, `; filled watch: entries N, probes P, µs U ...`, and as the black-box
//! meta `amd.filled_watch` (the same text). The lane's codes 817-824 are all used (p17-a1,
//! p15-a1), so this is a meta, not an event.
//!
//! Off (both unset, or any card not AMD's): [`complete_from`] is the old linear walk and
//! [`there`] is `mapped_bytes(..) >= len`, call for call; no counter writes, no clock read. The
//! views start at the same levels, so the recorded commands and the picture are as they were.
//! Frame generation is not touched.
//!
//! `crate::texevents` is the texture-upload lane's file: its three call sites are hook requests
//! (`research/speed-plan/exec/hooks/mips.md`, sc-streaming-07).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use super::super::{Switch, w0};
use crate::texevents::{NEVER_READ, NONE_THERE};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_FILLED_FAST";

static FAST: Switch = Switch::new(SWITCH);

/// The watch passes, the entries they looked at, their level tests and their microseconds.
static PASSES: w0::Counter = w0::Counter::new();
static ENTRIES: w0::Counter = w0::Counter::new();
static WATCH_TESTS: w0::Counter = w0::Counter::new();
static WATCH_US: w0::Counter = w0::Counter::new();
/// The slowest pass since the last line, in microseconds.
static MOST_US: AtomicU64 = AtomicU64::new(0);
/// The reads' level tests (`read_for_copy`'s exact first complete level).
static READ_TESTS: w0::Counter = w0::Counter::new();
/// The 64 KiB blocks asked by [`there`], both sites.
static BLOCKS: w0::Counter = w0::Counter::new();

/// Whether the fewer looks are on: [`SWITCH`] on an AMD card.
#[inline]
pub(crate) fn fast() -> bool {
    FAST.on()
}

/// The first level in `[held, end)` whose test `complete` passes, or [`NONE_THERE`]: the old
/// walk, the same as `texevents::complete_from` before (the oracle of the fast answers).
fn linear(held: u32, end: u32, complete: impl FnMut(u32) -> bool) -> u32 {
    let mut complete = complete;
    (held..end)
        .find(|&level| complete(level))
        .unwrap_or(NONE_THERE)
}

/// `texevents::complete_from`'s answer: the first level in `[held, end)` (title levels; `end` is
/// the layout's mips, at least `held + 1`) whose bytes are all there by `complete`, or
/// [`NONE_THERE`].
///
/// `below`: [`NEVER_READ`] asks for the exact level (a read). Another value (the watch's
/// `present`) asks only whether the answer is below it: then the result is below `below`
/// exactly when the exact answer is (with `fast`, it is `below - 1` or the last level when one
/// is complete, else [`NONE_THERE`]).
///
/// `per_level`: whether the layout has pieces per level (`texevents::runs(layout, 1)` is
/// `Some`), so the tests are monotone; asked only with `fast`. Off (`fast` false), or without
/// pieces per level: the old walk, test for test.
pub(crate) fn complete_from(
    fast: bool,
    held: u32,
    end: u32,
    below: u32,
    per_level: impl FnOnce() -> bool,
    complete: impl FnMut(u32) -> bool,
) -> u32 {
    let watch = below != NEVER_READ;
    let counted = w0::on();
    let mut complete = complete;
    let test = |level: u32| {
        if watch { &WATCH_TESTS } else { &READ_TESTS }.add_if(counted, 1);
        complete(level)
    };
    answer(fast && per_level(), held, end, below, test)
}

/// [`complete_from`]'s choice, pure (`monotone`: fast and pieces per level).
fn answer(
    monotone: bool,
    held: u32,
    end: u32,
    below: u32,
    mut test: impl FnMut(u32) -> bool,
) -> u32 {
    let end = end.max(held.saturating_add(1));
    if !monotone {
        return linear(held, end, test);
    }
    if below != NEVER_READ {
        // Only "is one below `below` complete?": by monotony, the last level below it decides.
        let top = below.min(end);
        if top <= held {
            return NONE_THERE;
        }
        return if test(top - 1) { top - 1 } else { NONE_THERE };
    }
    // The first complete level: tests are false then true from some level on.
    let (mut lo, mut hi) = (held, end);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if test(mid) { hi = mid } else { lo = mid + 1 }
    }
    if lo < end { lo } else { NONE_THERE }
}

/// Whether every byte of `[at, at + len)` is there by 64 KiB block: with `fast`
/// [`mapped_all`], stopping at the first missing block; off `mapped_bytes(..) >= len`, as before.
#[inline]
pub(crate) fn there(fast: bool, at: u64, len: u64) -> bool {
    if fast {
        mapped_all(at, len)
    } else {
        crate::texture::mapped_bytes(at as *const u8, len as usize) >= len
    }
}

/// The 64 KiB block the title maps memory in (`crate::texture::mapped_bytes`).
const BLOCK: usize = 64 << 10;
const KERNEL_PAGE: usize = 4096;
/// Blocks asked of the kernel in one query (as `mapped_bytes`).
const BATCH: usize = 256;

/// `mapped_bytes(at, len) >= len`, asked block by block the same way (one page of each block:
/// the working set, else a guarded one-byte read), but stopping at the first block not there.
pub(crate) fn mapped_all(at: u64, len: u64) -> bool {
    use windows_sys::Win32::System::ProcessStatus::{
        K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if len == 0 {
        return true;
    }
    let start = at as usize;
    let end = start.saturating_add(len as usize);
    if !crate::texture::committed(at as *const u8, 1)
        && !crate::texture::committed((end - 1) as *const u8, 1)
    {
        return false;
    }
    // SAFETY: plain data.
    let mut info: [PSAPI_WORKING_SET_EX_INFORMATION; BATCH] = unsafe { std::mem::zeroed() };
    let (all, asked) = blocks_all(
        start,
        len as usize,
        |probes, valid| {
            for (entry, &probe) in info.iter_mut().zip(probes) {
                entry.VirtualAddress = probe as *mut _;
            }
            let n = probes.len();
            // SAFETY: `n` entries of the size given; our own process.
            let ok = unsafe {
                K32QueryWorkingSetEx(
                    GetCurrentProcess(),
                    info.as_mut_ptr().cast(),
                    (n * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32,
                )
            } != 0;
            for (v, entry) in valid.iter_mut().zip(&info[..n]) {
                // SAFETY: plain data the query filled in.
                *v = ok && unsafe { entry.VirtualAttributes.Flags } & 1 != 0;
            }
        },
        |probe| {
            let mut byte = [0u8];
            crate::host::read_into(probe as *const u8, &mut byte)
        },
    );
    BLOCKS.add(asked);
    all
}

/// Pure walk of [`mapped_all`]: the blocks of `[start, start + len)` (`len` > 0), each asked at
/// the page of its first byte in the range, in batches of [`BATCH`] (`query`: the working set's
/// answer for each probe), a block not in it read once (`read`); stops at the first block
/// neither finds. Returns (all there, blocks asked).
fn blocks_all(
    start: usize,
    len: usize,
    mut query: impl FnMut(&[usize], &mut [bool]),
    mut read: impl FnMut(usize) -> bool,
) -> (bool, u64) {
    let last_byte = start.saturating_add(len - 1);
    let (first, last) = (start / BLOCK, last_byte / BLOCK);
    let mut probes = [0usize; BATCH];
    let mut valid = [false; BATCH];
    let mut asked = 0u64;
    let mut block = first;
    while block <= last {
        let n = (last - block + 1).min(BATCH);
        for (i, probe) in probes[..n].iter_mut().enumerate() {
            *probe = ((block + i) * BLOCK).max(start) & !(KERNEL_PAGE - 1);
        }
        query(&probes[..n], &mut valid[..n]);
        for i in 0..n {
            asked += 1;
            if !valid[i] && !read(probes[i]) {
                return (false, asked);
            }
        }
        block += n;
    }
    (true, asked)
}

/// A watch pass begins (`texevents::filled_watch`, after its every-8-frames check): a clock only
/// while [`w0::on`].
#[inline]
pub(crate) fn pass_began() -> Option<Instant> {
    w0::on().then(Instant::now)
}

/// The watch pass begun at `began` looked at `entries` entries.
#[inline]
pub(crate) fn pass_ended(began: Option<Instant>, entries: usize) {
    let Some(began) = began else { return };
    let us = began.elapsed().as_micros() as u64;
    PASSES.add(1);
    ENTRIES.add(entries as u64);
    WATCH_US.add(us);
    MOST_US.fetch_max(us, Relaxed);
}

/// The fields for the flicker line, from the minute's counts.
#[allow(clippy::too_many_arguments)]
fn fields(
    passes: u64,
    entries: u64,
    probes: u64,
    us: u64,
    most: u64,
    reads: u64,
    blocks: u64,
    fast: bool,
) -> String {
    format!(
        "; filled watch: entries {entries}, probes {probes}, µs {us} (slowest pass {most} µs, passes {passes}); \
         read tests {reads}, blocks asked {blocks} ({}{})",
        w0::SWITCH,
        if fast {
            ", CMAC_AMD_FILLED_FAST on"
        } else {
            ""
        }
    )
}

/// The flicker line's minute (`super::minute_if`, already only while [`w0::on`]).
pub(super) fn minute(line: &mut String) {
    let (passes, entries, probes, us, most) =
        (PASSES.take(), ENTRIES.take(), WATCH_TESTS.take(), WATCH_US.take(), MOST_US.swap(0, Relaxed));
    let (reads, blocks, fast) = (READ_TESTS.take(), BLOCKS.take(), fast());
    let text = fields(passes, entries, probes, us, most, reads, blocks, fast);
    mudskipper_blackbox::set_meta("amd.filled_watch", text.trim_start_matches("; "));
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    super::super::event(
        super::EV_FILLED_WATCH,
        u16::from(fast),
        [pack(passes, entries), probes, pack(us, most), pack(reads, blocks)],
    );
    line.push_str(&text);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A monotone texture: levels from `k` on are complete (`k` >= `end`: none).
    fn from(k: u32) -> impl Fn(u32) -> bool {
        move |level| level >= k
    }

    #[test]
    fn off_and_on_another_card_the_old_walk_runs_and_nothing_counts() {
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                // Neither switch is set in tests.
                assert!(!fast());
                assert!(!w0::on());
                for (held, end, k) in [(0, 12, 5), (2, 12, 11), (3, 9, 20), (0, 1, 0)] {
                    let mut asked = Vec::new();
                    let got = complete_from(
                        fast(),
                        held,
                        end,
                        NEVER_READ,
                        || panic!("off: never asked"),
                        |l| {
                            asked.push(l);
                            from(k)(l)
                        },
                    );
                    assert_eq!(got, linear(held, end, from(k)));
                    let walked: Vec<u32> = (held..end)
                        .take_while(|&l| l < k)
                        .chain((k < end).then_some(k))
                        .collect();
                    assert_eq!(
                        asked, walked,
                        "off: the same tests in the same order as before"
                    );
                    // The watch's call: the same walk too.
                    let mut asked = 0;
                    let w = complete_from(
                        fast(),
                        held,
                        end,
                        7,
                        || panic!("off: never asked"),
                        |l| {
                            asked += 1;
                            from(k)(l)
                        },
                    );
                    assert_eq!(w, got);
                    assert_eq!(asked, walked.len());
                }
                assert!(pass_began().is_none(), "off: no clock read");
                pass_ended(None, 9);
                assert_eq!(
                    (
                        PASSES.get(),
                        ENTRIES.get(),
                        WATCH_TESTS.get(),
                        READ_TESTS.get()
                    ),
                    (0, 0, 0, 0)
                );
                let mut line = "session watch: flicker counters".to_owned();
                super::super::minute(&mut line);
                assert_eq!(
                    line, "session watch: flicker counters",
                    "off: the flicker line is as it was"
                );
            });
        }
    }

    #[test]
    fn the_fast_answers_agree_with_the_old_walk() {
        // The oracle: every held, end, first complete level and `present` of a monotone texture.
        for held in 0..6u32 {
            for end in held + 1..16 {
                for k in held..end + 2 {
                    let old = linear(held, end, from(k));
                    let mut tests = 0;
                    let exact = answer(true, held, end, NEVER_READ, |l| {
                        tests += 1;
                        from(k)(l)
                    });
                    assert_eq!(exact, old, "held {held}, end {end}, from {k}");
                    assert!(
                        tests <= 32 - (end - held).leading_zeros() + 1,
                        "binary: {tests} tests"
                    );
                    let presents = (0..end + 2).chain([NONE_THERE]);
                    for present in presents {
                        let mut tests = 0;
                        let fast = answer(true, held, end, present, |l| {
                            tests += 1;
                            from(k)(l)
                        });
                        assert_eq!(
                            fast < present,
                            old < present,
                            "held {held}, end {end}, from {k}, present {present}"
                        );
                        assert!(tests <= 1, "the watch: one test at most");
                    }
                }
            }
        }
    }

    #[test]
    fn without_pieces_per_level_the_old_walk_runs_even_when_fast() {
        // All or nothing (a thick array): level 0 whole, later levels never, held alone tested.
        let odd = |l: u32| l == 0;
        assert_eq!(complete_from(true, 0, 10, NEVER_READ, || false, odd), 0);
        assert_eq!(complete_from(true, 0, 10, 5, || false, odd), 0);
        assert_eq!(
            complete_from(true, 2, 10, NONE_THERE, || false, |l| l == 2),
            2
        );
        // With per_level the watch would ask level 9 alone and miss it: why per_level is asked.
        assert_eq!(answer(true, 0, 10, 5, odd), NONE_THERE);
    }

    #[test]
    fn none_there_is_judged_by_the_last_level() {
        let mut asked = Vec::new();
        let got = answer(true, 2, 12, NONE_THERE, |l| {
            asked.push(l);
            l >= 11
        });
        assert_eq!((got, asked), (11, vec![11]));
        assert_eq!(answer(true, 2, 12, NONE_THERE, |_| false), NONE_THERE);
        // `present` at or under `held`: nothing is below it, nothing is asked.
        assert_eq!(answer(true, 4, 12, 4, |_| panic!("not asked")), NONE_THERE);
        assert_eq!(answer(true, 4, 12, 0, |_| panic!("not asked")), NONE_THERE);
    }

    /// Blocks of `[start, start + len)` there by `there(block)`; the old sum (`mapped_bytes`).
    fn old_sum(start: usize, len: usize, there: impl Fn(usize) -> bool) -> u64 {
        let end = start + len;
        let (first, last) = (start / BLOCK, (start + len - 1) / BLOCK);
        (first..=last)
            .filter(|&b| there(b))
            .map(|b| ((b * BLOCK + BLOCK).min(end) - (b * BLOCK).max(start)) as u64)
            .sum()
    }

    #[test]
    fn mapped_all_agrees_with_the_old_sum_and_stops_at_the_first_missing_block() {
        let cases: [(usize, usize, &[usize]); 5] = [
            (0x10_0000, 0x40_0000, &[]),
            (0x10_1234, 0x40_0000, &[5]),
            (0x10_0000, 300 * BLOCK, &[299]),
            (0x10_0000, 300 * BLOCK, &[3, 250]),
            (0x10_8000, 10, &[]),
        ];
        for (start, len, missing) in cases {
            let first_block = start / BLOCK;
            let there = |b: usize| !missing.contains(&(b - first_block));
            let mut probes_seen = Vec::new();
            let (all, asked) = blocks_all(
                start,
                len,
                |probes, valid| {
                    for (v, &p) in valid.iter_mut().zip(probes) {
                        probes_seen.push(p);
                        // The working set answers for every other block; reads for the rest.
                        *v = there(p / BLOCK) && (p / BLOCK).is_multiple_of(2);
                    }
                },
                |p| there(p / BLOCK),
            );
            assert_eq!(
                all,
                old_sum(start, len, there) >= len as u64,
                "{start:#x} {len:#x} {missing:?}"
            );
            assert_eq!(
                probes_seen[0],
                start & !(KERNEL_PAGE - 1),
                "the first probe is the start's page"
            );
            let blocks = ((start + len - 1) / BLOCK - first_block + 1) as u64;
            match missing.first() {
                Some(&m) => assert_eq!(asked, m as u64 + 1, "stops at the first missing block"),
                None => assert_eq!(asked, blocks),
            }
        }
    }

    #[test]
    fn on_real_memory_both_ways_say_the_same() {
        let buf = vec![1u8; 3 * BLOCK + 123];
        let at = buf.as_ptr() as u64;
        for (off, len) in [(0, buf.len()), (17, 2 * BLOCK), (BLOCK + 5, 10), (0, 0)] {
            let (off, len) = (off as u64, len as u64);
            assert_eq!(
                there(true, at + off, len),
                there(false, at + off, len),
                "{off} {len}"
            );
            assert!(there(true, at + off, len));
        }
    }

    #[test]
    fn the_fields_say_the_watch() {
        let f = fields(7, 1800, 1800, 950, 210, 40, 9000, true);
        assert_eq!(
            f,
            "; filled watch: entries 1800, probes 1800, µs 950 (slowest pass 210 µs, passes 7); read tests 40, \
             blocks asked 9000 (CMAC_AMD_W0_COUNTERS, CMAC_AMD_FILLED_FAST on)"
        );
        assert!(fields(0, 0, 0, 0, 0, 0, 0, false).ends_with("(CMAC_AMD_W0_COUNTERS)"));
    }
}
