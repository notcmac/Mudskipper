//! B5's saved choices, `cache\tuning\tuning.bin` (the learning plan's §5 B5, design-b5b6b8
//! §1.2): its layout, read and written whole. Pure: [`decode`] and [`encode`] touch no file;
//! [`write_whole`] writes beside the file and renames over it, so a run killed in the write
//! leaves the old file whole.
//!
//! All integers little-endian. A 160-byte header (identity, counts, CRC-32 of bytes 0..156),
//! then records `u16 kind, u16 length, payload, u32 CRC-32 of kind..payload`. A record of a
//! kind this build does not know is kept as it was (a newer build's file survives an older
//! build's rewrite); a record whose CRC fails is dropped alone; a bad header is [`Damage`]
//! (the caller keeps the file aside as `tuning.bad.bin` and starts empty). Nothing here panics
//! on any input.
//!
//! Privacy: PCI ids, the driver's version, BLAKE3 hashes, knob words and counts. No path, no
//! name, no position.
//!
//! Cache: NONE.

use super::{Verdict, VariantId};
use cmac_pipeline::packfile::crc32;

/// The file's magic and format version.
pub(crate) const MAGIC: [u8; 8] = *b"CMACTUN1";
pub(crate) const VERSION: u32 = 1;
/// The header's size; the CRC sits in its last four bytes.
pub(crate) const HEADER: usize = 160;

/// Header flag: tuning off after two bad ends in a row (B8).
pub(crate) const FLAG_OFF_AFTER_BAD_ENDS: u32 = 1 << 0;
/// Header flag: candidates were seeded from a starting pack (B7).
pub(crate) const FLAG_FROM_PACK: u32 = 1 << 1;

/// Record kinds.
pub(crate) const KIND_PROGRAM: u16 = 1;
pub(crate) const KIND_VARIANT: u16 = 2;
pub(crate) const KIND_SESSION: u16 = 5;
/// Kinds 6 and 7: the rewrite search's (the plan's §6c, `super::search`). Kinds 3 (`Switch`)
/// and 4 (`ConstFields`) are design-b5b6b8's, reserved.
pub(crate) const KIND_CHAIN: u16 = 6;
pub(crate) const KIND_SEARCH: u16 = 7;

/// The card and its driver, as the host device reads them (DXGI's adapter description and the
/// UMD version).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Card {
    pub vendor: u32,
    pub device: u32,
    pub subsys: u32,
    pub revision: u32,
    pub driver: u64,
}

impl Card {
    /// The same card (the driver aside).
    pub(crate) fn same_card(&self, other: &Card) -> bool {
        (self.vendor, self.device, self.subsys, self.revision) == (other.vendor, other.device, other.subsys, other.revision)
    }
}

/// The header (design-b5b6b8 §1.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Header {
    pub flags: u32,
    pub card: Card,
    /// BLAKE3 of the game's executable.
    pub game: [u8; 32],
    /// The translator's identity (`cmac_shader::sources()` and the AMD code key).
    pub translator: [u8; 32],
    /// B1's knob meaning version.
    pub knobs_version: u32,
    /// Runs that reached the world with the tuning on.
    pub runs: u32,
    /// Bad ends in a row (B8).
    pub bad_ends: u8,
    /// The last end as `live.bin` said it at this start (`live::End::header_code`: 0 clean, 1 card
    /// lost, 2 unclean, 3 ended by the tool, 4 no marker).
    pub last_end: u8,
    /// The stamp ([`super::live::Marker::stamp`]) of the end marker this file's judgement came
    /// from (bytes 120-127, reserved before: an older build reads and writes 0). A marker with
    /// this stamp is never judged again (its removal failed after the judgement was saved).
    pub judged: u64,
}

/// Kind 1: a program on the hot list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProgramRec {
    /// The container hash (`cmac_shader::emit::by_hash::hash`).
    pub program: u64,
    pub stage: u8,
    /// Bit 0: never tuned (the check refuses it: atomics, racy reads).
    pub flags: u8,
    /// The variant in use (an index into its variants), 0xff the original.
    pub chosen: u8,
    /// BLAKE3 (16 bytes) of the original's DXIL.
    pub orig_dxil: [u8; 16],
    pub last_seen_run: u32,
    pub dispatches_last_run: u32,
    /// Its card time a frame, µs (ms ×1000), when it was listed hot.
    pub ms_x1000: u32,
}

/// Program flag: never tuned.
pub(crate) const PROGRAM_NEVER: u8 = 1 << 0;

/// Kind 2: one variant of a program, with its verdict and its proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VariantRec {
    pub program: u64,
    pub variant: VariantId,
    /// BLAKE3 (16 bytes) of the original's and the variant's DXIL when the record was made: the
    /// DXIL rule (a verdict stands only for the same code).
    pub orig_dxil: [u8; 16],
    pub dxil: [u8; 16],
    pub state: Verdict,
    /// The first differing byte offset, or a reason code (by state).
    pub detail: u32,
    pub compares: u32,
    /// Distinct scenes seen in passing compares (saturating).
    pub scenes: u16,
    /// Distinct runs with passing compares.
    pub runs: u8,
    /// Unclean ends with it live (B8).
    pub suspect: u8,
    pub orig_ns: u32,
    pub var_ns: u32,
    pub mad_ns: u32,
    pub duel_frames: u32,
    pub last_run: u32,
    /// Bit 0 dormant (its code changed; kept for a way back), bit 1 from a starting pack.
    pub flags: u8,
    /// Runs in a row it was asked for and not made (2: refused).
    pub not_made: u8,
}

/// Variant flag: dormant.
pub(crate) const VARIANT_DORMANT: u8 = 1 << 0;
/// Variant flag: tried because a starting pack named it.
pub(crate) const VARIANT_FROM_PACK: u8 = 1 << 1;
/// Variant flag: it won a duel in a run that checked it (`CheckedThisRun`): it becomes `Won`
/// once its proof spans the runs.
pub(crate) const VARIANT_DUEL_WON: u8 = 1 << 2;

impl VariantRec {
    pub(crate) fn new(program: u64, variant: VariantId, orig_dxil: [u8; 16], dxil: [u8; 16]) -> Self {
        VariantRec {
            program,
            variant,
            orig_dxil,
            dxil,
            state: Verdict::Untried,
            detail: 0,
            compares: 0,
            scenes: 0,
            runs: 0,
            suspect: 0,
            orig_ns: 0,
            var_ns: 0,
            mad_ns: 0,
            duel_frames: 0,
            last_run: 0,
            flags: 0,
            not_made: 0,
        }
    }

    pub(crate) fn dormant(&self) -> bool {
        self.flags & VARIANT_DORMANT != 0
    }
}

/// Kind 5: one tuning run (a ring of the last [`SESSIONS_KEPT`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionRec {
    pub run: u32,
    /// The tune mode as event 860 bits 54-55 hold it.
    pub mode: u8,
    pub seconds: u32,
    pub checks: u32,
    pub adopted: u8,
    pub rejected: u8,
    /// How it ended (`live::End::header_code`).
    pub end: u8,
}

/// Kind 6: one rule chain tried on a program by the rewrite search (§6c). The chain is rule
/// ids, never code: the translator applies it again at each start. Its sibling is the variant
/// `VariantId { spare: slot, ..base }`, whose verdict is in its [`VariantRec`] like any other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChainRec {
    pub program: u64,
    /// 1..=255: the variant's `spare` byte.
    pub slot: u8,
    /// The rule ids (`super::search::Chain::pack`).
    pub chain: u32,
    /// The rule set's version it was made under (a new rule set drops it).
    pub rules_version: u32,
    /// The variant the chain is applied over (B1's knobs, C1's constants), `spare` 0.
    pub base: VariantId,
    /// The search round that made it (1..=4).
    pub round: u8,
    /// `CHAIN_*`.
    pub flags: u8,
    /// The cost estimate's weight when it was picked (saturating).
    pub weight: u32,
    pub made_run: u32,
}

/// Chain flag: banned (it differed, crashed or was refused): never tried again until the rule
/// set changes; kept over a driver, game or translator change.
pub(crate) const CHAIN_BANNED: u8 = 1 << 0;
/// Chain flag: its verdict is in, its round counted it.
pub(crate) const CHAIN_SETTLED: u8 = 1 << 1;
/// Chain flag: it won its round and became the start of the next.
pub(crate) const CHAIN_WON: u8 = 1 << 2;

/// Kind 7: one program's rewrite search (§6c).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchRec {
    pub program: u64,
    pub rules_version: u32,
    /// The variant the search started from (`spare` 0).
    pub base: VariantId,
    /// Rounds planned (at most `search::ROUNDS`).
    pub rounds: u8,
    /// Sibling pipelines asked for over the search's life (at most `search::LIFETIME`).
    pub made: u8,
    /// The best chain so far (its slot), 0: the base.
    pub best: u8,
    /// `SEARCH_*`.
    pub flags: u8,
    pub last_run: u32,
}

/// Search flag: finished (no gain of 3 %, the limits reached, or nothing left to try).
pub(crate) const SEARCH_DONE: u8 = 1 << 0;

/// Sessions kept in the ring.
pub(crate) const SESSIONS_KEPT: usize = 8;

/// The whole file, decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tuning {
    pub header: Header,
    pub programs: Vec<ProgramRec>,
    pub variants: Vec<VariantRec>,
    pub sessions: Vec<SessionRec>,
    /// The rewrite search's chains and programs (§6c).
    pub chains: Vec<ChainRec>,
    pub searches: Vec<SearchRec>,
    /// Records of a kind this build does not read, kept as they came.
    pub other: Vec<(u16, Vec<u8>)>,
}

/// Why a file could not be read at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Damage {
    /// Shorter than the header.
    Short,
    /// Not this file's magic.
    Magic,
    /// Another (older) format version.
    Version,
    /// A newer build's format version: not damage. The file is left as it is and the tuning is
    /// off for this run, so going back to an older build loses nothing (review waves 0-2,
    /// mod.rs:895).
    Newer,
    /// The header's CRC failed.
    HeaderCrc,
}

impl Damage {
    pub(crate) const fn words(self) -> &'static str {
        match self {
            Damage::Short => "shorter than its header",
            Damage::Magic => "not a tuning file",
            Damage::Version => "another format version",
            Damage::Newer => "a newer build's format",
            Damage::HeaderCrc => "its header's check failed",
        }
    }
}

/// What [`decode`] read: the file, and how many records it dropped for a failed CRC or a
/// short payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub tuning: Tuning,
    pub dropped: u32,
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
}

/// A reader that gives zeros past the end (a short record is caught by its length first).
struct R<'a> {
    b: &'a [u8],
    at: usize,
}

impl R<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        if let Some(s) = self.b.get(self.at..self.at + N) {
            out.copy_from_slice(s);
        }
        self.at += N;
        out
    }
    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }
}

/// The least payload of each kind this build reads (a longer one is a newer build's, read as
/// far as this build knows it).
const PROGRAM_LEN: usize = 8 + 1 + 1 + 1 + 16 + 4 + 4 + 4;
const VARIANT_LEN: usize = 8 + 8 + 16 + 16 + 1 + 4 + 4 + 2 + 1 + 1 + 4 * 5 + 1 + 1;
const SESSION_LEN: usize = 4 + 1 + 4 + 4 + 1 + 1 + 1;
const CHAIN_LEN: usize = 8 + 1 + 4 + 4 + 8 + 1 + 1 + 4 + 4;
const SEARCH_LEN: usize = 8 + 4 + 8 + 1 + 1 + 1 + 1 + 4;

fn header_bytes(h: &Header, records: u32) -> [u8; HEADER] {
    let mut w = W(Vec::with_capacity(HEADER));
    w.bytes(&MAGIC)
        .u32(VERSION)
        .u32(h.flags)
        .u32(h.card.vendor)
        .u32(h.card.device)
        .u32(h.card.subsys)
        .u32(h.card.revision)
        .u64(h.card.driver)
        .bytes(&h.game)
        .bytes(&h.translator)
        .u32(h.knobs_version)
        .u32(h.runs)
        .u8(h.bad_ends)
        .u8(h.last_end)
        .bytes(&[0; 2])
        .u32(records)
        .u64(h.judged)
        .bytes(&[0; 28]);
    debug_assert_eq!(w.0.len(), HEADER - 4);
    let crc = crc32(&w.0);
    w.u32(crc);
    let mut out = [0u8; HEADER];
    out.copy_from_slice(&w.0);
    out
}

fn record(out: &mut Vec<u8>, kind: u16, payload: &[u8]) {
    let start = out.len();
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&u16::try_from(payload.len()).unwrap_or(u16::MAX).to_le_bytes());
    out.extend_from_slice(&payload[..payload.len().min(usize::from(u16::MAX))]);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_le_bytes());
}

fn program_payload(p: &ProgramRec) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(PROGRAM_LEN));
    w.u64(p.program)
        .u8(p.stage)
        .u8(p.flags)
        .u8(p.chosen)
        .bytes(&p.orig_dxil)
        .u32(p.last_seen_run)
        .u32(p.dispatches_last_run)
        .u32(p.ms_x1000);
    w.0
}

fn variant_payload(v: &VariantRec) -> Vec<u8> {
    // `CheckedThisRun` is this run's alone: it reads back as `Checking`.
    let state = if v.state == Verdict::CheckedThisRun { Verdict::Checking } else { v.state };
    let mut w = W(Vec::with_capacity(VARIANT_LEN));
    w.u64(v.program)
        .u64(v.variant.pack())
        .bytes(&v.orig_dxil)
        .bytes(&v.dxil)
        .u8(state.code())
        .u32(v.detail)
        .u32(v.compares)
        .u16(v.scenes)
        .u8(v.runs)
        .u8(v.suspect)
        .u32(v.orig_ns)
        .u32(v.var_ns)
        .u32(v.mad_ns)
        .u32(v.duel_frames)
        .u32(v.last_run)
        .u8(v.flags)
        .u8(v.not_made);
    w.0
}

fn session_payload(s: &SessionRec) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(SESSION_LEN));
    w.u32(s.run).u8(s.mode).u32(s.seconds).u32(s.checks).u8(s.adopted).u8(s.rejected).u8(s.end);
    w.0
}

fn chain_payload(c: &ChainRec) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(CHAIN_LEN));
    w.u64(c.program).u8(c.slot).u32(c.chain).u32(c.rules_version).u64(c.base.pack()).u8(c.round).u8(c.flags).u32(c.weight).u32(c.made_run);
    w.0
}

fn search_payload(s: &SearchRec) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(SEARCH_LEN));
    w.u64(s.program).u32(s.rules_version).u64(s.base.pack()).u8(s.rounds).u8(s.made).u8(s.best).u8(s.flags).u32(s.last_run);
    w.0
}

/// The whole file's bytes.
pub(crate) fn encode(t: &Tuning) -> Vec<u8> {
    let sessions = &t.sessions[t.sessions.len().saturating_sub(SESSIONS_KEPT)..];
    let records = t.programs.len() + t.variants.len() + sessions.len() + t.chains.len() + t.searches.len() + t.other.len();
    let mut out = Vec::with_capacity(HEADER + records * 96);
    out.extend_from_slice(&header_bytes(&t.header, u32::try_from(records).unwrap_or(u32::MAX)));
    for p in &t.programs {
        record(&mut out, KIND_PROGRAM, &program_payload(p));
    }
    for v in &t.variants {
        record(&mut out, KIND_VARIANT, &variant_payload(v));
    }
    for s in sessions {
        record(&mut out, KIND_SESSION, &session_payload(s));
    }
    for c in &t.chains {
        record(&mut out, KIND_CHAIN, &chain_payload(c));
    }
    for s in &t.searches {
        record(&mut out, KIND_SEARCH, &search_payload(s));
    }
    for (kind, payload) in &t.other {
        record(&mut out, *kind, payload);
    }
    out
}

/// The file read back. A bad header is [`Damage`]; a bad record is dropped alone.
pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded, Damage> {
    let Some(head) = bytes.get(..HEADER) else {
        return Err(Damage::Short);
    };
    if head[..8] != MAGIC {
        return Err(Damage::Magic);
    }
    let mut r = R { b: head, at: 8 };
    match r.u32() {
        VERSION => {}
        v if v > VERSION => return Err(Damage::Newer),
        _ => return Err(Damage::Version),
    }
    let crc = u32::from_le_bytes([head[156], head[157], head[158], head[159]]);
    if crc32(&head[..156]) != crc {
        return Err(Damage::HeaderCrc);
    }
    let flags = r.u32();
    let card = Card { vendor: r.u32(), device: r.u32(), subsys: r.u32(), revision: r.u32(), driver: r.u64() };
    let game = r.take::<32>();
    let translator = r.take::<32>();
    let knobs_version = r.u32();
    let runs = r.u32();
    let bad_ends = r.u8();
    let last_end = r.u8();
    let _reserved = r.take::<2>();
    let records = r.u32();
    let judged = r.u64();
    let header = Header { flags, card, game, translator, knobs_version, runs, bad_ends, last_end, judged };
    let mut t = Tuning { header, ..Tuning::default() };
    let mut dropped = 0u32;
    let mut seen = 0u32;
    let mut at = HEADER;
    while at < bytes.len() {
        seen += 1;
        let Some(head) = bytes.get(at..at + 4) else {
            dropped += 1;
            break;
        };
        let kind = u16::from_le_bytes([head[0], head[1]]);
        let len = usize::from(u16::from_le_bytes([head[2], head[3]]));
        let end = at + 4 + len;
        let Some(crc) = bytes.get(end..end + 4) else {
            // Torn at the end: nothing after it can be found.
            dropped += 1;
            break;
        };
        let crc = u32::from_le_bytes([crc[0], crc[1], crc[2], crc[3]]);
        let payload = &bytes[at + 4..end];
        if crc32(&bytes[at..end]) != crc || !read_record(&mut t, kind, payload) {
            dropped += 1;
        }
        at = end + 4;
    }
    // A file cut at a record boundary (a power cut before its data reached the disk) reads
    // cleanly: the header's count says what is missing (review waves 0-2, file.rs:504).
    dropped += records.saturating_sub(seen);
    Ok(Decoded { tuning: t, dropped })
}

/// One record into `t`: false when its payload is too short for its kind or its state is
/// unknown.
fn read_record(t: &mut Tuning, kind: u16, payload: &[u8]) -> bool {
    let mut r = R { b: payload, at: 0 };
    match kind {
        KIND_PROGRAM if payload.len() >= PROGRAM_LEN => {
            t.programs.push(ProgramRec {
                program: r.u64(),
                stage: r.u8(),
                flags: r.u8(),
                chosen: r.u8(),
                orig_dxil: r.take(),
                last_seen_run: r.u32(),
                dispatches_last_run: r.u32(),
                ms_x1000: r.u32(),
            });
            true
        }
        KIND_VARIANT if payload.len() >= VARIANT_LEN => {
            let program = r.u64();
            let variant = VariantId::unpack(r.u64());
            let orig_dxil = r.take();
            let dxil = r.take();
            let Some(state) = Verdict::of_code(r.u8()) else {
                return false;
            };
            t.variants.push(VariantRec {
                program,
                variant,
                orig_dxil,
                dxil,
                state,
                detail: r.u32(),
                compares: r.u32(),
                scenes: r.u16(),
                runs: r.u8(),
                suspect: r.u8(),
                orig_ns: r.u32(),
                var_ns: r.u32(),
                mad_ns: r.u32(),
                duel_frames: r.u32(),
                last_run: r.u32(),
                flags: r.u8(),
                not_made: r.u8(),
            });
            true
        }
        KIND_SESSION if payload.len() >= SESSION_LEN => {
            t.sessions.push(SessionRec {
                run: r.u32(),
                mode: r.u8(),
                seconds: r.u32(),
                checks: r.u32(),
                adopted: r.u8(),
                rejected: r.u8(),
                end: r.u8(),
            });
            true
        }
        KIND_CHAIN if payload.len() >= CHAIN_LEN => {
            t.chains.push(ChainRec {
                program: r.u64(),
                slot: r.u8(),
                chain: r.u32(),
                rules_version: r.u32(),
                base: VariantId::unpack(r.u64()),
                round: r.u8(),
                flags: r.u8(),
                weight: r.u32(),
                made_run: r.u32(),
            });
            true
        }
        KIND_SEARCH if payload.len() >= SEARCH_LEN => {
            t.searches.push(SearchRec {
                program: r.u64(),
                rules_version: r.u32(),
                base: VariantId::unpack(r.u64()),
                rounds: r.u8(),
                made: r.u8(),
                best: r.u8(),
                flags: r.u8(),
                last_run: r.u32(),
            });
            true
        }
        KIND_PROGRAM | KIND_VARIANT | KIND_SESSION | KIND_CHAIN | KIND_SEARCH => false,
        _ => {
            t.other.push((kind, payload.to_vec()));
            true
        }
    }
}

/// Writes `bytes` to `dir\name`: beside it under a name of this process first, then renamed
/// over it. The folder is made when missing.
pub(crate) fn write_whole(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    write_part(dir, name, bytes, false)
}

/// [`write_whole`] with the part file flushed to the disk before the rename, so a power cut
/// right after cannot leave the new name over bytes never written (review waves 0-2,
/// file.rs:504): for `tuning.bin`, written at most once a minute and off the frame's thread.
pub(crate) fn write_whole_synced(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    write_part(dir, name, bytes, true)
}

fn write_part(dir: &std::path::Path, name: &str, bytes: &[u8], sync: bool) -> std::io::Result<()> {
    use std::io::Write as _;
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let written = std::fs::File::create(&part).and_then(|mut f| {
        f.write_all(bytes)?;
        if sync { f.sync_all() } else { Ok(()) }
    });
    written.and_then(|()| std::fs::rename(&part, dir.join(name))).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample() -> Tuning {
        let mut v = VariantRec::new(0x1234, VariantId { knobs: 0x55, replacement: 2, constants: 0, spare: 0 }, [1; 16], [2; 16]);
        v.state = Verdict::Adopted;
        v.compares = 240;
        v.scenes = 4;
        v.runs = 2;
        v.orig_ns = 900_000;
        v.var_ns = 800_000;
        let mut bad = VariantRec::new(0x1234, VariantId { knobs: 0x66, ..VariantId::default() }, [1; 16], [3; 16]);
        bad.state = Verdict::BadDifferent;
        bad.detail = 0x40;
        Tuning {
            header: Header {
                flags: FLAG_FROM_PACK,
                card: Card { vendor: 0x1002, device: 0x744c, subsys: 0x1234_5678, revision: 0xc8, driver: 0x0020_0000_7d1d_07da },
                game: [7; 32],
                translator: [9; 32],
                knobs_version: 1,
                runs: 5,
                bad_ends: 1,
                last_end: 1,
                judged: 0x1234_5678_9abc_def1,
            },
            programs: vec![ProgramRec { program: 0x1234, stage: 5, flags: 0, chosen: 0, orig_dxil: [1; 16], last_seen_run: 5, dispatches_last_run: 900, ms_x1000: 1500 }],
            variants: vec![v, bad],
            sessions: vec![SessionRec { run: 5, mode: 3, seconds: 600, checks: 1200, adopted: 1, rejected: 1, end: 0 }],
            chains: vec![ChainRec {
                program: 0x1234,
                slot: 1,
                chain: 0x0302,
                rules_version: 1,
                base: VariantId { knobs: 0x55, ..VariantId::default() },
                round: 2,
                flags: CHAIN_SETTLED | CHAIN_WON,
                weight: 900,
                made_run: 4,
            }],
            searches: vec![SearchRec {
                program: 0x1234,
                rules_version: 1,
                base: VariantId { knobs: 0x55, ..VariantId::default() },
                rounds: 2,
                made: 4,
                best: 1,
                flags: 0,
                last_run: 5,
            }],
            other: vec![(3, vec![1, 2, 3])],
        }
    }

    #[test]
    fn tuning_file_round_trips() {
        let t = sample();
        let bytes = encode(&t);
        assert_eq!(&bytes[..8], b"CMACTUN1");
        let d = decode(&bytes).unwrap();
        assert_eq!(d.dropped, 0);
        assert_eq!(d.tuning, t);
        assert_eq!((d.tuning.chains.len(), d.tuning.searches.len()), (1, 1), "the search's records round trip");
        // `CheckedThisRun` reads back as `Checking`.
        let mut t2 = t.clone();
        t2.variants[0].state = Verdict::CheckedThisRun;
        assert_eq!(decode(&encode(&t2)).unwrap().tuning.variants[0].state, Verdict::Checking);
        // The ring keeps the last eight sessions.
        let mut t3 = t.clone();
        t3.sessions = (0..12).map(|run| SessionRec { run, ..SessionRec::default() }).collect();
        let back = decode(&encode(&t3)).unwrap().tuning;
        assert_eq!(back.sessions.iter().map(|s| s.run).collect::<Vec<_>>(), (4..12).collect::<Vec<_>>());
    }

    #[test]
    fn a_torn_or_damaged_file_starts_empty_and_a_bad_record_drops_alone() {
        let bytes = encode(&sample());
        assert_eq!(decode(&bytes[..100]), Err(Damage::Short));
        let mut wrong = bytes.clone();
        wrong[0] = b'X';
        assert_eq!(decode(&wrong), Err(Damage::Magic));
        let mut version = bytes.clone();
        version[8] = 9;
        assert_eq!(decode(&version), Err(Damage::Newer));
        version[8] = 0;
        assert_eq!(decode(&version), Err(Damage::Version));
        let mut header = bytes.clone();
        header[20] ^= 1;
        assert_eq!(decode(&header), Err(Damage::HeaderCrc));
        // The first record's payload changed: only it is dropped.
        let mut rec = bytes.clone();
        rec[HEADER + 6] ^= 0xff;
        let d = decode(&rec).unwrap();
        assert_eq!(d.dropped, 1);
        assert!(d.tuning.programs.is_empty());
        assert_eq!(d.tuning.variants.len(), 2);
        // Torn in the last record.
        let d = decode(&bytes[..bytes.len() - 2]).unwrap();
        assert_eq!(d.dropped, 1);
        assert_eq!(d.tuning.variants.len(), 2);
        assert!(d.tuning.other.is_empty());
        // Any bytes at all: never a panic.
        for n in 0..bytes.len() {
            let _ = decode(&bytes[..n]);
        }
    }

    /// Review waves 0-2, file.rs:504: a file cut at a record boundary counts what is missing.
    #[test]
    fn a_file_cut_at_a_record_boundary_counts_the_missing_records() {
        let bytes = encode(&sample());
        let d = decode(&bytes[..HEADER + 4 + PROGRAM_LEN + 4]).unwrap();
        // (sample: a program, two variants, a session, a chain, a search and an unknown record)
        assert_eq!((d.tuning.programs.len(), d.dropped), (1, 6));
        assert_eq!(decode(&bytes[..HEADER]).unwrap().dropped, 7);
    }

    #[test]
    fn synced_whole_writes_leave_no_part_file() {
        let dir = std::env::temp_dir().join(format!("cmac-tune-synced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_whole_synced(&dir, "tuning.bin", &encode(&sample())).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["tuning.bin"]);
        // A folder in the file's place: the write fails and leaves no part file.
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("tuning.bin")).unwrap();
        assert!(write_whole_synced(&blocked, "tuning.bin", b"x").is_err());
        assert_eq!(std::fs::read_dir(&blocked).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_record_kind_is_kept_by_its_length() {
        let mut t = sample();
        t.other = vec![(40, vec![9; 300]), (41, Vec::new())];
        let d = decode(&encode(&t)).unwrap();
        assert_eq!(d.dropped, 0);
        assert_eq!(d.tuning.other, t.other);
        assert_eq!(d.tuning.variants, t.variants, "what follows an unknown kind is still read");
        // A longer payload of a known kind (a newer build's) is read as far as this build knows.
        let mut bytes = encode(&Tuning { header: t.header, ..Tuning::default() });
        let mut payload = program_payload(&t.programs[0]);
        payload.extend_from_slice(&[0xaa; 12]);
        record(&mut bytes, KIND_PROGRAM, &payload);
        assert_eq!(decode(&bytes).unwrap().tuning.programs, t.programs);
    }

    #[test]
    fn whole_writes_leave_no_part_file() {
        let dir = std::env::temp_dir().join(format!("cmac-tune-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_whole(&dir, "tuning.bin", &encode(&sample())).unwrap();
        write_whole(&dir, "tuning.bin", &encode(&sample())).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["tuning.bin"]);
        assert_eq!(decode(&std::fs::read(dir.join("tuning.bin")).unwrap()).unwrap().tuning, sample());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
