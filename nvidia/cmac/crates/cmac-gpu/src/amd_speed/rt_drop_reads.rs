//! Lane rt-distant (to-do item 4, 2026-12-28), a measurement: `CMAC_AMD_RT_DROP_READS` (off by
//! default; on only on an AMD card, vendor 0x1002, [`super::Switch`]). Counters and a log line
//! only: nothing the card draws changes, no read-back, no wait.
//!
//! Why: on native Windows AMD a ray-query program whose structure view names a top level that is
//! not built is dropped (`crate::rt`'s `unbuilt_drops`, `CMAC_EMPTY_TLAS_FALLBACK`). For two
//! distant-shadow programs (e8c962358d862e3f and afeea48bbb9913ad) that happens every world frame
//! [measured, order 66 follow-up 3]. Whether the drop changes the picture depends on whether what
//! the program would have written is read later. This lane counts it, per 5 s window.
//!
//! How [read in code]:
//! - While a draw or dispatch binds (`crate::draw`'s `bind_variant`, [`binding`]), each texture it
//!   takes as unordered access through its tables (`crate::host::HostList::uses`, [`used`]) is
//!   noted on this thread. The tables are bound before the structure views, so a program dropped
//!   at its structure view has its tables' textures noted.
//! - At a not-built drop (`crate::rt`'s `note_unbuilt_drop`, [`dropped`]) those textures are
//!   "armed": the program would have written them and did not.
//! - Every later use of an armed texture (any list, any thread, in recording order on the CPU) is
//!   counted: a read (a shader read, a copy source, or unordered access, which may read) before any
//!   other write ("fresh": it sees what the dropped program left), a read after another program
//!   wrote it ("after another write"), a use by a program that is itself dropped at its top level
//!   ("by dropped programs", not counted as a write), and the first write by another ("overwritten").
//!   The dropped program's own uses are left out. A new drop arms the texture again.
//!
//! Limits [read in code]: textures only (a buffer the program writes is not seen; a drop with no
//! texture noted is counted as "none seen"); a table that stands since an earlier draw of the same
//! list asks nothing again (`crate::draw`'s `Steady`), so its textures can be missed and reads are
//! a lower bound; recording order on the CPU, not the card's; a texture address freed and made
//! again could be taken for the old one.
//!
//! Counted ([`window`]): the line `host ray tracing: programs dropped at a top level not built ...`
//! each 5 s window with a drop or an armed texture, the black box's `rtacc_unbuilt_reads` ([`EVENT`],
//! one per program listed) and the meta `rt.unbuilt_reads.last`. Off (unset, or any other card,
//! NVIDIA's included): every hook returns at one load, nothing is noted.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_RT_DROP_READS";

static ON: super::Switch = super::Switch::new(SWITCH);

/// The black box's `rtacc_unbuilt_reads` (164, the RT accuracy range): one a program listed in a
/// window. `aux` its rank in the line; text its hash; words: drops; pack32(textures armed, drops
/// with no texture seen); pack32(fresh reads, reads after another write); pack32(uses by dropped
/// programs, overwrites).
pub(crate) const EVENT: u16 = mudskipper_blackbox::schema::EventKind::RtaccUnbuiltReads as u16;

/// Programs kept (a later one's drops are counted apart).
const MOST_PROGRAMS: usize = 16;
/// Armed textures kept.
const MOST_ARMED: usize = 64;
/// Unordered textures noted in one bind.
const MOST_PENDING: usize = 16;
/// Programs a line names.
const LINE_PROGRAMS: usize = 4;
/// Readers a program lists.
const LINE_READERS: usize = 4;

/// Unordered access (`D3D12_RESOURCE_STATE_UNORDERED_ACCESS`).
const UNORDERED_ACCESS: u32 = 0x8;

/// Whether the lane is on: the switch on an AMD card.
pub(crate) fn on() -> bool {
    ON.on()
}

thread_local! {
    /// The bind on this thread: whether one is under way, and its program (0 if not known).
    static BINDING: Cell<(bool, u64)> = const { Cell::new((false, 0)) };
    /// The textures the bind on this thread took as unordered access.
    static PENDING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// A bind under way on this thread ([`binding`]); its drop ends it.
pub(crate) struct Binding((bool, u64));

impl Drop for Binding {
    fn drop(&mut self) {
        BINDING.set(self.0);
        PENDING.with_borrow_mut(Vec::clear);
    }
}

/// A draw's or dispatch's bind of `program` begins on this thread (only while on).
pub(crate) fn binding(program: u64) -> Binding {
    PENDING.with_borrow_mut(Vec::clear);
    Binding(BINDING.replace((true, program)))
}

/// Armed textures now (no lock on the use path while 0).
static ARMED: AtomicUsize = AtomicUsize::new(0);

/// `crate::host::HostList::uses` (only while on): a title texture (`texture`, its host copy's
/// address) is used as `wanted` asks, a write when `write`.
pub(crate) fn used(texture: usize, wanted: u32, write: bool) {
    let (in_bind, program) = BINDING.get();
    if in_bind && wanted & UNORDERED_ACCESS != 0 {
        PENDING.with_borrow_mut(|p| {
            if p.len() < MOST_PENDING && !p.contains(&texture) {
                p.push(texture);
            }
        });
    }
    if ARMED.load(Relaxed) == 0 {
        return;
    }
    let read = !write || wanted & UNORDERED_ACCESS != 0;
    let user = if in_bind { program } else { 0 };
    tally().used(texture, user, read, write);
}

/// `crate::rt`'s `note_unbuilt_drop` (only while on): program `hash` was dropped, its top level
/// not built, in the bind under way on this thread.
pub(crate) fn dropped(hash: &str) {
    let program = u64::from_str_radix(hash, 16).unwrap_or(0);
    let textures = PENDING.with_borrow(Clone::clone);
    tally().dropped(program, &textures);
}

static TALLY: Mutex<Tally> = Mutex::new(Tally::new());

fn tally() -> std::sync::MutexGuard<'static, Tally> {
    TALLY.lock().unwrap_or_else(|e| e.into_inner())
}

/// One dropped program's window.
#[derive(Clone, Debug, Default, PartialEq)]
struct Program {
    hash: u64,
    drops: u64,
    total: u64,
    armed: u64,
    none_seen: u64,
    fresh: u64,
    after_write: u64,
    by_dropped: u64,
    overwrites: u64,
    readers: Vec<(u64, u64)>,
}

impl Program {
    fn clear_window(&mut self) {
        *self = Self { hash: self.hash, total: self.total, ..Self::default() };
    }

    fn read_by(&mut self, reader: u64) {
        if let Some(r) = self.readers.iter_mut().find(|r| r.0 == reader) {
            r.1 += 1;
        } else if self.readers.len() < MOST_PROGRAMS {
            self.readers.push((reader, 1));
        }
    }

    /// What the window says of it.
    fn verdict(&self) -> &'static str {
        if self.drops > 0 && self.none_seen == self.drops {
            "no texture it writes seen (a buffer, or tables standing): no verdict"
        } else if self.fresh > 0 {
            "read before anything else writes it: the drop can reach the picture"
        } else if self.armed > 0 {
            "not read before another write: the drop does not reach the picture through textures"
        } else {
            "no drop this window"
        }
    }
}

/// An armed texture: `program` (an index of [`Tally::programs`]) did not write it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Armed {
    texture: usize,
    program: usize,
    overwritten: bool,
}

#[derive(Debug)]
struct Tally {
    programs: Vec<Program>,
    armed: Vec<Armed>,
    /// Drops of programs past [`MOST_PROGRAMS`], and arms past [`MOST_ARMED`], this window.
    others: u64,
    full: u64,
}

impl Tally {
    const fn new() -> Self {
        Self { programs: Vec::new(), armed: Vec::new(), others: 0, full: 0 }
    }

    fn dropped(&mut self, program: u64, textures: &[usize]) {
        let at = match self.programs.iter().position(|p| p.hash == program) {
            Some(at) => at,
            None if self.programs.len() < MOST_PROGRAMS => {
                self.programs.push(Program { hash: program, ..Program::default() });
                self.programs.len() - 1
            }
            None => {
                self.others += 1;
                return;
            }
        };
        let p = &mut self.programs[at];
        p.drops += 1;
        p.total += 1;
        if textures.is_empty() {
            p.none_seen += 1;
        }
        for &texture in textures {
            let armed = Armed { texture, program: at, overwritten: false };
            if let Some(a) = self.armed.iter_mut().find(|a| a.texture == texture) {
                *a = armed;
            } else if self.armed.len() < MOST_ARMED {
                self.armed.push(armed);
            } else {
                self.full += 1;
                continue;
            }
            self.programs[at].armed += 1;
        }
        ARMED.store(self.armed.len(), Relaxed);
    }

    fn used(&mut self, texture: usize, user: u64, read: bool, write: bool) {
        let Some(a) = self.armed.iter_mut().find(|a| a.texture == texture) else { return };
        let owner = a.program;
        if user != 0 && self.programs[owner].hash == user {
            return;
        }
        let by_dropped = user != 0 && self.programs.iter().any(|p| p.hash == user);
        if by_dropped {
            self.programs[owner].by_dropped += 1;
            return;
        }
        if read {
            if a.overwritten {
                self.programs[owner].after_write += 1;
            } else {
                self.programs[owner].fresh += 1;
                self.programs[owner].read_by(user);
            }
        }
        if write && !a.overwritten {
            a.overwritten = true;
            self.programs[owner].overwrites += 1;
        }
    }

    /// The window's line (`None` with nothing to say), its programs in drop order; then the window
    /// is cleared, and the armed textures of programs not dropped in it are let go.
    fn close(&mut self, seconds: f64, frames: u64, empty_bound: u64) -> Option<(String, Vec<Program>)> {
        if self.programs.iter().all(|p| p.drops == 0) && self.armed.is_empty() && empty_bound == 0 {
            return None;
        }
        let mut listed: Vec<Program> = self.programs.iter().filter(|p| p.drops > 0 || p.fresh + p.after_write > 0).cloned().collect();
        listed.sort_by(|a, b| b.drops.cmp(&a.drops).then(a.hash.cmp(&b.hash)));
        listed.truncate(LINE_PROGRAMS);
        let per = |n: u64| if frames == 0 { 0.0 } else { n as f64 / frames as f64 };
        let mut line = format!(
            "host ray tracing: programs dropped at a top level not built, last {seconds:.1} s ({frames} frames, {SWITCH}):"
        );
        for p in &mut listed {
            p.readers.sort_by(|a, b| b.1.cmp(&a.1));
            let readers: Vec<String> = p.readers.iter().take(LINE_READERS).map(|(r, n)| format!("{r:016x}={n}")).collect();
            let _ = write!(
                line,
                " {:016x} dropped {} ({:.2} a frame, {} in all), textures it writes armed {}, drops with none seen {}; \
                 read later {} before another write, {} after one, {} by dropped programs; overwritten {}; readers [{}]: {};",
                p.hash,
                p.drops,
                per(p.drops),
                p.total,
                p.armed,
                p.none_seen,
                p.fresh,
                p.after_write,
                p.by_dropped,
                p.overwrites,
                readers.join(","),
                p.verdict(),
            );
        }
        let _ = write!(line, " textures armed now {}, other programs' drops {}, arms over room {}, unbuilt views bound empty {empty_bound} ({:.2} a frame)", self.armed.len(), self.others, self.full, per(empty_bound));
        let quiet: Vec<usize> = (0..self.programs.len()).filter(|&i| self.programs[i].drops == 0).collect();
        self.armed.retain(|a| !quiet.contains(&a.program));
        ARMED.store(self.armed.len(), Relaxed);
        for p in &mut self.programs {
            p.clear_window();
        }
        self.others = 0;
        self.full = 0;
        Some((line, listed))
    }
}

fn pack32(hi: u64, lo: u64) -> u64 {
    (hi.min(u64::from(u32::MAX)) << 32) | lo.min(u64::from(u32::MAX))
}

/// `crate::host`'s every-second report: each 5 s, the window's line, events and meta (only while
/// on).
pub(crate) fn window() {
    if !on() {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let now = std::time::Instant::now();
    let seconds = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            Some(l) => {
                *last = Some(now);
                now.duration_since(l).as_secs_f64()
            }
            None => {
                *last = Some(now);
                FRAMES.store(crate::queue::presented(), Relaxed);
                return;
            }
        }
    };
    let presented = crate::queue::presented();
    let frames = presented.saturating_sub(FRAMES.swap(presented, Relaxed));
    let empty_bound = super::rt_unbuilt_view::take_window();
    let Some((line, listed)) = tally().close(seconds, frames, empty_bound) else { return };
    tracing::info!("{line}");
    for (rank, p) in listed.iter().enumerate() {
        mudskipper_blackbox::event_raw(
            EVENT,
            rank as u16,
            mudskipper_blackbox::intern(&format!("{:016x}", p.hash)),
            [p.drops, pack32(p.armed, p.none_seen), pack32(p.fresh, p.after_write), pack32(p.by_dropped, p.overwrites)],
            None,
        );
    }
    mudskipper_blackbox::set_meta("rt.unbuilt_reads.last", &line);
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u64 = 0xe8c9_6235_8d86_2e3f;
    const B: u64 = 0xafee_a48b_bb99_13ad;
    const SIB: u64 = 0x1782_9ac7_1aab_4e8d;
    const READER: u64 = 0x1111;

    #[test]
    fn a_read_before_another_write_is_fresh() {
        let mut t = Tally::new();
        t.dropped(A, &[10]);
        t.used(10, READER, true, false);
        // A pure write by another (a target, a copy's destination) is not a read.
        t.used(10, SIB, false, true);
        t.used(10, READER, true, false);
        let p = &t.programs[0];
        assert_eq!((p.drops, p.armed, p.fresh, p.overwrites, p.after_write), (1, 1, 1, 1, 1));
        assert_eq!(p.readers, vec![(READER, 1)]);
        assert!(p.verdict().starts_with("read before"));
    }

    #[test]
    fn own_and_dropped_uses_are_apart_and_a_new_drop_arms_again() {
        let mut t = Tally::new();
        t.dropped(A, &[10]);
        t.dropped(B, &[20]);
        // A's own use, and B (dropped too) reading and writing A's texture.
        t.used(10, A, true, true);
        t.used(10, B, true, true);
        let a = &t.programs[0];
        assert_eq!((a.fresh, a.overwrites, a.by_dropped), (0, 0, 1));
        t.used(10, SIB, false, true);
        t.dropped(A, &[10]);
        t.used(10, 0, true, false);
        let a = &t.programs[0];
        assert_eq!((a.drops, a.overwrites, a.fresh, a.after_write), (2, 1, 1, 0));
        assert_eq!(a.readers, vec![(0, 1)]);
    }

    #[test]
    fn a_drop_with_no_texture_gives_no_verdict_and_unarmed_uses_count_nothing() {
        let mut t = Tally::new();
        t.dropped(A, &[]);
        t.used(99, READER, true, false);
        let p = &t.programs[0];
        assert_eq!((p.none_seen, p.fresh), (1, 0));
        assert!(p.verdict().starts_with("no texture"));
    }

    #[test]
    fn the_window_closes_lists_and_lets_quiet_programs_go() {
        let mut t = Tally::new();
        assert!(t.close(5.0, 300, 0).is_none());
        t.dropped(A, &[10]);
        t.used(10, READER, true, false);
        let (line, listed) = t.close(5.0, 300, 0).expect("a drop");
        assert!(line.contains("e8c962358d862e3f dropped 1"), "{line}");
        assert!(line.contains("read later 1 before another write"), "{line}");
        assert_eq!(listed.len(), 1);
        // A kept, cleared; its texture still armed after a window with a drop.
        assert_eq!(t.programs[0].drops, 0);
        assert_eq!(t.programs[0].total, 1);
        assert_eq!(t.armed.len(), 1);
        // A window with no drop lets the armed texture go.
        let _ = t.close(5.0, 300, 0);
        assert!(t.armed.is_empty());
        assert!(t.close(5.0, 300, 0).is_none());
        // `CMAC_AMD_RT_UNBUILT_VIEW_EMPTY`: views bound empty and no drop still say the line.
        let (line, listed) = t.close(5.0, 300, 600).expect("views bound empty");
        assert!(line.contains("unbuilt views bound empty 600 (2.00 a frame)"), "{line}");
        assert!(listed.is_empty());
    }

    #[test]
    fn room_is_bounded() {
        let mut t = Tally::new();
        for i in 0..(MOST_PROGRAMS as u64 + 3) {
            t.dropped(i + 1, &[]);
        }
        assert_eq!(t.programs.len(), MOST_PROGRAMS);
        assert_eq!(t.others, 3);
        let textures: Vec<usize> = (0..MOST_ARMED + 5).collect();
        t.dropped(1, &textures);
        assert_eq!(t.armed.len(), MOST_ARMED);
        assert_eq!(t.full, 5);
    }

    #[test]
    fn off_on_another_card() {
        assert!(!super::super::on_for(true, false));
        assert!(!super::super::on_for(false, true));
    }

    #[test]
    fn pack32_saturates() {
        assert_eq!(pack32(1, 2), (1 << 32) | 2);
        assert_eq!(pack32(u64::MAX, 0) >> 32, u64::from(u32::MAX));
    }
}
