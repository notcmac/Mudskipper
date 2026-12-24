//! Diagnostics (the learning plan's Phase 0, 2026-12-23): which bytes of
//! the table constant views a few named programs read never changed over a
//! run. It bounds what learned constants (C1) could ever fix in place.
//!
//! `CMAC_CONST_PROBE=<hash,hash,...>` names the programs (at most
//! [`MOST`], by the 16-digit hash the card times name them with). Each
//! bind of a named program's constant view in the heap view
//! ([`super::read_past`]'s sites) copies the bytes the stage can read (at
//! most [`BYTES`]) and marks every byte that differs from the first copy.
//! The report says, per view, which dwords never changed: positions only,
//! never the values (C1 learns those itself).
//!
//! Diagnostics builds only, a child of `constcheck` for its safe readers
//! of title memory. "Becomes default or removed": removed in C1's change,
//! whose learner replaces it, or at Gate 0 if C1 is dropped. It never
//! ships in a release build.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The most programs named.
const MOST: usize = 32;
/// The most bytes copied of one view.
const BYTES: u32 = 4096;
/// The most views kept, all programs together.
const MOST_VIEWS: usize = 512;

/// A view a program reads: the program's hash, the table's root
/// parameter, the view's dword in the table.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub(crate) struct Place {
    pub(crate) program: String,
    pub(crate) param: u8,
    pub(crate) dword: u32,
}

/// What was seen of one view.
#[derive(Default, Debug)]
pub(crate) struct Seen {
    /// The bytes of the first bind.
    first: Vec<u8>,
    /// A bit per byte: differed from `first` at some bind. A byte past
    /// `first`'s end at a later, longer bind counts as changed.
    changed: Vec<u8>,
    /// Binds seen, and of them those whose bytes could not be read.
    binds: u64,
    not_read: u64,
    /// The first and last frame of a bind.
    frames: (u64, u64),
}

/// The programs named, read once.
fn names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        std::env::var("CMAC_CONST_PROBE")
            .ok()
            .map(|v| parse(&v))
            .unwrap_or_default()
    })
}

/// The list's names: comma, semicolon or space apart, lowercase, at most
/// [`MOST`]; a name that is not 16 hex digits is left out.
pub(crate) fn parse(value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in value.split([',', ';', ' ']).map(str::trim).filter(|n| !n.is_empty()) {
        let name = name.to_ascii_lowercase();
        if name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()) && !out.contains(&name) {
            out.push(name);
        }
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// Whether the probe runs at all: one load once the list is read.
pub(crate) fn on() -> bool {
    !names().is_empty()
}

/// Whether the translation at `translated` (its address, as `read_past`'s
/// place carries it; translations are kept for good) is a named program's:
/// its name, asked of `program` once per translation.
fn watched(translated: usize, program: impl FnOnce() -> String) -> Option<String> {
    static KNOWN: OnceLock<Mutex<HashMap<usize, Option<String>>>> = OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    if let Some(name) = known.lock().unwrap_or_else(|e| e.into_inner()).get(&translated) {
        return name.clone();
    }
    let name = program();
    let name = names().contains(&name).then_some(name);
    known.lock().unwrap_or_else(|e| e.into_inner()).insert(translated, name.clone());
    name
}

static SEEN: Mutex<Vec<(Place, Seen)>> = Mutex::new(Vec::new());
/// Views not kept because [`MOST_VIEWS`] were.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// A bind's constant view (`size` bytes at `address`) that the stage at
/// `place` (translation address, root parameter, dword) reads up to byte
/// `end` at fixed offsets and `computed` times at offsets its code
/// computes.
pub(crate) fn seen(
    place: (usize, u8, u32),
    address: u64,
    size: u32,
    end: u32,
    computed: u32,
    program: impl FnOnce() -> String,
) {
    if !on() {
        return;
    }
    let Some(program) = watched(place.0, program) else {
        return;
    };
    let len = readable_len(size, end, computed);
    let now = if len == 0 {
        None
    } else {
        super::readable(address, address + u64::from(len)).map(|_held| {
            let mut bytes = Vec::new();
            // SAFETY: title memory that views show whole and that stays
            // mapped while `_held` lives.
            unsafe { super::append(&mut bytes, address, len as usize) };
            bytes
        })
    };
    let at = Place { program, param: place.1, dword: place.2 };
    let frame = crate::frame::current();
    let mut all = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let i = match all.iter().position(|(p, _)| *p == at) {
        Some(i) => i,
        None if all.len() >= MOST_VIEWS => {
            DROPPED.fetch_add(1, Relaxed);
            return;
        }
        None => {
            all.push((at, Seen::default()));
            all.len() - 1
        }
    };
    note(&mut all[i].1, now.as_deref(), frame);
}

/// The bytes worth copying: the view's size where the code computes an
/// offset, else up to the end of its fixed reads; at most [`BYTES`].
pub(crate) fn readable_len(size: u32, end: u32, computed: u32) -> u32 {
    let len = if computed != 0 { size } else { end.min(size) };
    len.min(BYTES)
}

/// One bind's bytes (`None`: not read) into what was seen.
pub(crate) fn note(seen: &mut Seen, now: Option<&[u8]>, frame: u64) {
    if seen.binds == 0 {
        seen.frames.0 = frame;
    }
    seen.binds += 1;
    seen.frames.1 = frame;
    let Some(now) = now else {
        seen.not_read += 1;
        return;
    };
    if seen.first.is_empty() && seen.changed.is_empty() {
        seen.first = now.to_vec();
        seen.changed = vec![0; now.len().div_ceil(8)];
        return;
    }
    merge(&seen.first, now, &mut seen.changed);
}

/// ORs the bytes of `now` that differ from `first` into `changed` (a bit
/// per byte of `first`, grown to `now`'s length: a byte past `first`'s end
/// counts as changed).
pub(crate) fn merge(first: &[u8], now: &[u8], changed: &mut Vec<u8>) {
    let n = first.len().max(now.len());
    if changed.len() < n.div_ceil(8) {
        changed.resize(n.div_ceil(8), 0);
    }
    for i in 0..n {
        if first.get(i) != now.get(i) && i < now.len() {
            changed[i / 8] |= 1 << (i % 8);
        }
    }
}

/// The dwords of the first `len` bytes none of whose bytes changed, as
/// ranges of dword indices (`[from, to)`).
pub(crate) fn steady_dwords(changed: &[u8], len: usize) -> Vec<(usize, usize)> {
    let bit = |i: usize| changed.get(i / 8).is_some_and(|b| b & (1 << (i % 8)) != 0);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for d in 0..len / 4 {
        if (d * 4..d * 4 + 4).any(bit) {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.1 == d => last.1 = d + 1,
            _ => out.push((d, d + 1)),
        }
    }
    out
}

fn ranges(r: &[(usize, usize)]) -> String {
    if r.is_empty() {
        return "none".to_owned();
    }
    r.iter()
        .map(|&(a, b)| if b == a + 1 { format!("{a}") } else { format!("{a}-{}", b - 1) })
        .collect::<Vec<_>>()
        .join(",")
}

/// One view's report line: positions and counts only.
pub(crate) fn describe(place: &Place, seen: &Seen) -> String {
    let len = seen.first.len();
    let steady = steady_dwords(&seen.changed, len);
    let n: usize = steady.iter().map(|r| r.1 - r.0).sum();
    format!(
        "constant probe: {} s{}+{}: {} binds ({} not read) over frames {}..{}; bytes 0..{len}: never changed {n}/{} \
         dwords ({})",
        place.program,
        place.param,
        place.dword,
        seen.binds,
        seen.not_read,
        seen.frames.0,
        seen.frames.1,
        len / 4,
        ranges(&steady),
    )
}

/// The whole run's table so far, beside `constcheck`'s line. It is the same
/// at the run's end, so the last one in the log is the run's.
pub(crate) fn line() {
    if !on() {
        return;
    }
    let mut all: Vec<String> = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(p, s)| describe(p, s))
        .collect();
    all.sort();
    tracing::debug!(
        "constant probe (CMAC_CONST_PROBE): {} programs named, {} views seen, {} not kept",
        names().len(),
        all.len(),
        DROPPED.load(Relaxed)
    );
    for d in all {
        tracing::debug!("  {d}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_keeps_only_program_hashes() {
        let names = parse(" 0123456789ABCDEF;0123456789abcdef, short, 0123456789abcdeg fedcba9876543210 ");
        assert_eq!(names, vec!["0123456789abcdef".to_owned(), "fedcba9876543210".to_owned()]);
        let many: String = (0..40).map(|i| format!("{i:016x},")).collect();
        assert_eq!(parse(&many).len(), MOST);
    }

    #[test]
    fn only_the_bytes_a_stage_can_read_are_copied() {
        assert_eq!(readable_len(256, 64, 0), 64);
        assert_eq!(readable_len(48, 64, 0), 48);
        assert_eq!(readable_len(256, 64, 2), 256);
        assert_eq!(readable_len(65536, 0, 1), BYTES);
    }

    #[test]
    fn a_changed_byte_marks_its_dword_and_no_other() {
        let mut seen = Seen::default();
        let first = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        note(&mut seen, Some(&first), 10);
        let mut second = first;
        second[5] = 0xff;
        note(&mut seen, Some(&second), 11);
        note(&mut seen, None, 12);
        assert_eq!(seen.binds, 3);
        assert_eq!(seen.not_read, 1);
        assert_eq!(seen.frames, (10, 12));
        assert_eq!(steady_dwords(&seen.changed, first.len()), vec![(0, 1), (2, 3)]);
        // Back to the first bytes: a change once seen stays.
        note(&mut seen, Some(&first), 13);
        assert_eq!(steady_dwords(&seen.changed, first.len()), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn a_longer_read_counts_its_new_bytes_as_changed_but_not_a_shorter_one() {
        let mut changed = vec![0u8; 1];
        merge(&[0; 8], &[0; 4], &mut changed);
        assert_eq!(steady_dwords(&changed, 8), vec![(0, 2)]);
        merge(&[0; 8], &[0; 12], &mut changed);
        assert_eq!(changed.len(), 2);
        assert_eq!(steady_dwords(&changed, 12), vec![(0, 2)]);
    }

    #[test]
    fn the_line_names_positions_not_values() {
        let place = Place { program: "0123456789abcdef".to_owned(), param: 3, dword: 8 };
        let mut seen = Seen::default();
        note(&mut seen, Some(&[0xaa; 16]), 5);
        let mut other = [0xaa; 16];
        other[4] = 0xbb;
        note(&mut seen, Some(&other), 9);
        let line = describe(&place, &seen);
        assert!(line.contains("0123456789abcdef s3+8: 2 binds (0 not read) over frames 5..9"), "{line}");
        assert!(line.contains("never changed 3/4 dwords (0,2-3)"), "{line}");
        assert!(!line.contains("aa") && !line.contains("bb") && !line.contains("170"), "{line}");
    }
}
