//! B8's end marker, `cache\tuning\live.bin` (the learning plan's §5 B8, design-b5b6b8 §4.2,
//! review B §6.3): how the last run with the tuning at work ended, and what was live in it.
//! Nothing else in the engine records why a run ended, so a crash with a variant under test
//! would go unnoticed and be tried again at every start.
//!
//! Written whole and renamed, under 256 bytes: `Live` with its entries before a variant is
//! first used (and before each variant compile, kind 5), `Clean` at a clean end, `CardLost`
//! when the card is lost. Read at the next start by [`judge`]: a lost card condemns every
//! listed variant at once; an unclean end (a kill, a crash, a power cut) makes each a suspect,
//! and a second one condemns it. Two bad ends in a row turn the tuning off, saved choices
//! included, until a reset, a new driver or a new engine build.
//!
//! A run with the tuning off or only using saved choices never writes it.
//!
//! Cache: NONE.

use super::file::{FLAG_OFF_AFTER_BAD_ENDS, Tuning, VariantRec};
use super::{Verdict, VariantId};
use cmac_pipeline::packfile::crc32;

pub(crate) const NAME: &str = "live.bin";
const MAGIC: [u8; 8] = *b"CMACLIV1";
/// Entries kept (the file stays under 256 bytes).
pub(crate) const MOST: usize = 8;

/// How a run ended. Its code is the marker's `state` byte (design-b5b6b8 §4.2); the header's
/// `last_end` byte has its own order ([`End::header_code`]) and event 869 its own 2-bit field
/// (0 not known, 1 clean, 2 unclean or card lost, 3 ended by the tool: 2026-12-28, `last_end_field`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum End {
    Clean = 0,
    /// Still at work: if read at a start, the run did not end cleanly.
    Live = 1,
    CardLost = 2,
    /// The scene tool ended the run after a complete flight (the launcher rewrites `Live`, AMD
    /// only since 2026-12-28: `learning::flight_end_note`, in `cache\tuning`).
    EndedByTool = 3,
}

impl End {
    fn of(code: u8) -> Option<End> {
        [End::Clean, End::Live, End::CardLost, End::EndedByTool].get(usize::from(code)).copied()
    }

    /// The header's `last_end` byte (design-b5b6b8 §1.2): 0 clean, 1 card lost, 2 unclean, 3
    /// ended by the tool; 4 no marker (a first run, or after a reset; the design has no code for
    /// it, review waves 0-2, live.rs:169). The session record's `end` uses the same codes.
    pub(crate) const fn header_code(end: Option<End>) -> u8 {
        match end {
            Some(End::Clean) => 0,
            Some(End::CardLost) => 1,
            Some(End::Live) => 2,
            Some(End::EndedByTool) => 3,
            None => 4,
        }
    }

    pub(crate) const fn words(self) -> &'static str {
        match self {
            End::Clean => "clean",
            End::Live => "unclean (a crash, a kill or a power cut)",
            End::CardLost => "the card was lost",
            End::EndedByTool => "ended by the scene tool",
        }
    }
}

/// What a listed entry was doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// A variant under the exactness check.
    Check = 1,
    /// A variant in a timing duel.
    Duel = 2,
    /// A variant adopted but not yet confirmed (unused while Play waits for "Tune my PC").
    Unconfirmed = 3,
    /// An arm of the engine-wide switch duel (put off; the code stays claimed).
    SwitchArm = 4,
    /// A variant being made (compiled): a crash in the preparation names it.
    Making = 5,
}

impl Kind {
    fn of(code: u8) -> Option<Kind> {
        match code {
            1 => Some(Kind::Check),
            2 => Some(Kind::Duel),
            3 => Some(Kind::Unconfirmed),
            4 => Some(Kind::SwitchArm),
            5 => Some(Kind::Making),
            _ => None,
        }
    }
}

/// The marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Marker {
    pub state: End,
    pub run: u32,
    pub pid: u32,
    /// Unix seconds.
    pub started: u64,
    pub entries: Vec<(Kind, u64, VariantId)>,
}

impl Marker {
    /// What tells this marker from any other (its run, process and start), never 0; 0 for a
    /// torn marker, which has none of them (the header's `judged`).
    pub(crate) fn stamp(&self) -> u64 {
        if self.pid == 0 && self.started == 0 {
            return 0;
        }
        let mut h = blake3::Hasher::new();
        h.update(b"cmac tuning marker 1");
        h.update(&self.run.to_le_bytes());
        h.update(&self.pid.to_le_bytes());
        h.update(&self.started.to_le_bytes());
        u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().unwrap_or_default()) | 1
    }
}

pub(crate) fn encode(m: &Marker) -> Vec<u8> {
    let mut out = Vec::with_capacity(32 + MOST * 17 + 4);
    out.extend_from_slice(&MAGIC);
    out.push(m.state as u8);
    out.extend_from_slice(&m.run.to_le_bytes());
    out.extend_from_slice(&m.pid.to_le_bytes());
    out.extend_from_slice(&m.started.to_le_bytes());
    let entries = &m.entries[..m.entries.len().min(MOST)];
    out.push(entries.len() as u8);
    for (kind, program, variant) in entries {
        out.push(*kind as u8);
        out.extend_from_slice(&program.to_le_bytes());
        out.extend_from_slice(&variant.pack().to_le_bytes());
    }
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

/// The marker read back. A file that is there but torn or damaged reads as `Live` with no
/// entries: something ended the run while it was being written.
pub(crate) fn decode(b: &[u8]) -> Marker {
    let torn = Marker { state: End::Live, run: 0, pid: 0, started: 0, entries: Vec::new() };
    if b.len() < 30 || b[..8] != MAGIC {
        return torn;
    }
    let (body, crc) = b.split_at(b.len() - 4);
    if crc32(body) != u32::from_le_bytes([crc[0], crc[1], crc[2], crc[3]]) {
        return torn;
    }
    let u32_at = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap_or_default());
    let u64_at = |at: usize| u64::from_le_bytes(body[at..at + 8].try_into().unwrap_or_default());
    let Some(state) = End::of(body[8]) else {
        return torn;
    };
    let count = usize::from(body[25]);
    if body.len() != 26 + count * 17 {
        return torn;
    }
    let entries = (0..count)
        .filter_map(|i| {
            let at = 26 + i * 17;
            Some((Kind::of(body[at])?, u64_at(at + 1), VariantId::unpack(u64_at(at + 9))))
        })
        .collect();
    Marker { state, run: u32_at(9), pid: u32_at(13), started: u64_at(17), entries }
}

/// The marker in `dir`, `None` when there is none (a first run, or after a reset).
pub(crate) fn read(dir: &std::path::Path) -> Option<Marker> {
    std::fs::read(dir.join(NAME)).ok().map(|b| decode(&b))
}

pub(crate) fn write(dir: &std::path::Path, m: &Marker) -> std::io::Result<()> {
    super::file::write_whole(dir, NAME, &encode(m))
}

/// What [`judge`] did at a start, for event 869, 863 and the log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Judged {
    /// The last end, `None` with no marker.
    pub last: Option<End>,
    /// Variants condemned (`BadCrashed`), and made suspect.
    pub condemned: Vec<(u64, VariantId)>,
    pub suspects: Vec<(u64, VariantId)>,
    /// The tuning was turned off by this judgement (two bad ends in a row).
    pub turned_off: bool,
}

/// `BadCrashed` details.
pub(crate) const CRASH_CARD_LOST: u32 = 1;
pub(crate) const CRASH_UNCLEAN_TWICE: u32 = 2;

/// The last run's end applied to the saved choices (the module's rules).
pub(crate) fn judge(t: &mut Tuning, last: Option<&Marker>) -> Judged {
    let mut j = Judged { last: last.map(|m| m.state), ..Judged::default() };
    t.header.last_end = End::header_code(last.map(|m| m.state));
    let Some(m) = last else {
        return j;
    };
    match m.state {
        End::Clean | End::EndedByTool => t.header.bad_ends = 0,
        End::CardLost | End::Live => {
            t.header.bad_ends = t.header.bad_ends.saturating_add(1);
            for &(kind, program, variant) in &m.entries {
                if kind == Kind::SwitchArm {
                    continue;
                }
                // A variant named before its first record (a `Making` entry: the crash came in its
                // first compile) gets a placeholder record with no code yet, so the crash is pinned
                // on it; `carry::made` takes the code's hashes into it once it is made.
                let i = match t.variants.iter().position(|v| v.program == program && v.variant == variant && !v.dormant()) {
                    Some(i) => i,
                    None => {
                        t.variants.push(VariantRec::new(program, variant, [0; 16], [0; 16]));
                        t.variants.len() - 1
                    }
                };
                let v = &mut t.variants[i];
                if v.state.is_bad() {
                    continue;
                }
                v.suspect = v.suspect.saturating_add(1);
                if m.state == End::CardLost || v.suspect >= 2 {
                    v.state = Verdict::BadCrashed;
                    v.detail = if m.state == End::CardLost { CRASH_CARD_LOST } else { CRASH_UNCLEAN_TWICE };
                    j.condemned.push((program, variant));
                } else {
                    j.suspects.push((program, variant));
                }
            }
            if t.header.bad_ends >= 2 && t.header.flags & FLAG_OFF_AFTER_BAD_ENDS == 0 {
                t.header.flags |= FLAG_OFF_AFTER_BAD_ENDS;
                j.turned_off = true;
            }
        }
    }
    j
}

#[cfg(test)]
mod tests {
    use super::super::file::VariantRec;
    use super::*;

    fn v(k: u32) -> VariantId {
        VariantId { knobs: k, ..VariantId::default() }
    }

    fn tuning() -> Tuning {
        let mut t = Tuning::default();
        for k in 1..=3 {
            let mut r = VariantRec::new(7, v(k), [0; 16], [0; 16]);
            r.state = Verdict::Checking;
            t.variants.push(r);
        }
        t
    }

    fn marker(state: End, entries: &[(Kind, u32)]) -> Marker {
        Marker { state, run: 4, pid: 1234, started: 1_700_000_000, entries: entries.iter().map(|&(k, n)| (k, 7, v(n))).collect() }
    }

    #[test]
    fn live_marker_round_trips_and_a_torn_one_reads_as_live() {
        let m = marker(End::Live, &[(Kind::Check, 1), (Kind::Making, 2)]);
        let b = encode(&m);
        assert!(b.len() < 256);
        assert_eq!(decode(&b), m);
        let full = Marker { entries: (0..20).map(|i| (Kind::Duel, i, v(i as u32))).collect(), ..m.clone() };
        assert_eq!(decode(&encode(&full)).entries.len(), MOST);
        assert!(encode(&full).len() < 256);
        for n in 0..b.len() {
            let torn = decode(&b[..n]);
            assert_eq!((torn.state, torn.entries.len()), (End::Live, 0), "{n}");
        }
        let mut bad = b.clone();
        bad[30] ^= 1;
        assert_eq!(decode(&bad).state, End::Live);
        let clean = marker(End::Clean, &[]);
        assert_eq!(decode(&encode(&clean)), clean);
    }

    #[test]
    fn a_card_loss_condemns_at_once_an_unclean_end_twice() {
        let mut t = tuning();
        let j = judge(&mut t, Some(&marker(End::CardLost, &[(Kind::Duel, 1)])));
        assert_eq!(j.condemned, [(7, v(1))]);
        assert_eq!((t.variants[0].state, t.variants[0].detail), (Verdict::BadCrashed, CRASH_CARD_LOST));
        let mut t = tuning();
        let j = judge(&mut t, Some(&marker(End::Live, &[(Kind::Check, 2), (Kind::Making, 3)])));
        assert_eq!(j.suspects, [(7, v(2)), (7, v(3))]);
        assert_eq!(t.variants[1].state, Verdict::Checking);
        let j = judge(&mut t, Some(&marker(End::Live, &[(Kind::Check, 2)])));
        assert_eq!(j.condemned, [(7, v(2))]);
        assert_eq!((t.variants[1].state, t.variants[1].detail), (Verdict::BadCrashed, CRASH_UNCLEAN_TWICE));
    }

    /// Review waves 0-2, live.rs:181: a crash in a variant's first compile (a `Making` entry with
    /// no record yet) is pinned on it, not skipped.
    #[test]
    fn a_crash_in_the_first_making_is_pinned_on_the_variant() {
        let mut t = Tuning::default();
        let j = judge(&mut t, Some(&marker(End::Live, &[(Kind::Making, 9)])));
        assert_eq!(j.suspects, [(7, v(9))]);
        assert_eq!((t.variants.len(), t.variants[0].suspect, t.variants[0].dxil), (1, 1, [0; 16]));
        let j = judge(&mut t, Some(&marker(End::Live, &[(Kind::Making, 9)])));
        assert_eq!(j.condemned, [(7, v(9))]);
        assert_eq!((t.variants.len(), t.variants[0].state), (1, Verdict::BadCrashed));
        let mut t = Tuning::default();
        let j = judge(&mut t, Some(&marker(End::CardLost, &[(Kind::Making, 9)])));
        assert_eq!(j.condemned, [(7, v(9))]);
    }

    /// Review waves 0-2, live.rs:169: the header's `last_end` follows design-b5b6b8 §1.2, and no
    /// marker is told from a clean end.
    #[test]
    fn the_headers_last_end_follows_the_design() {
        let codes: Vec<u8> = [Some(End::Clean), Some(End::CardLost), Some(End::Live), Some(End::EndedByTool), None].into_iter().map(End::header_code).collect();
        assert_eq!(codes, [0, 1, 2, 3, 4]);
        let mut t = tuning();
        judge(&mut t, None);
        assert_eq!(t.header.last_end, 4, "no marker");
        judge(&mut t, Some(&marker(End::Clean, &[])));
        assert_eq!(t.header.last_end, 0);
        judge(&mut t, Some(&marker(End::Live, &[])));
        assert_eq!(t.header.last_end, 2, "unclean");
    }

    #[test]
    fn two_bad_ends_turn_tuning_off_and_a_clean_end_resets_the_count() {
        let mut t = tuning();
        assert!(!judge(&mut t, Some(&marker(End::Live, &[]))).turned_off);
        assert_eq!(t.header.bad_ends, 1);
        assert!(!judge(&mut t, Some(&marker(End::Clean, &[]))).turned_off);
        assert_eq!(t.header.bad_ends, 0);
        judge(&mut t, Some(&marker(End::Live, &[])));
        assert!(judge(&mut t, Some(&marker(End::CardLost, &[]))).turned_off);
        assert_ne!(t.header.flags & FLAG_OFF_AFTER_BAD_ENDS, 0);
        assert_eq!(t.header.last_end, 1, "card lost, as design-b5b6b8 §1.2 codes it");
        // The tool's end and no marker are no bad end.
        let mut t = tuning();
        judge(&mut t, Some(&marker(End::Live, &[])));
        judge(&mut t, Some(&marker(End::EndedByTool, &[])));
        assert_eq!(t.header.bad_ends, 0);
        assert_eq!(judge(&mut t, None), Judged::default());
    }

    #[test]
    fn the_marker_is_written_whole() {
        let dir = std::env::temp_dir().join(format!("cmac-tune-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read(&dir), None);
        let m = marker(End::Live, &[(Kind::Check, 1)]);
        write(&dir, &m).unwrap();
        assert_eq!(read(&dir), Some(m));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
