//! PO-M1 of the cut plan (2026-12-25), a measurement: `CMAC_TWIN_READERS=1`. Who reads a depth
//! texture after its colour twin was copied out into it (`crate::host`'s `twin_copy`, a copy out
//! of the twin), and how. AMD cards alone (vendor 0x1002): on any other card the switch is off
//! whatever its value, and nothing here runs. Counters and log lines only: nothing the card draws
//! changes, no read-back, no wait.
//!
//! Why: the copy out of the 4K depth twin in phase 15 (one CopyResource a frame, about 0.04 ms)
//! could go if every shader view of the depth texture read the twin itself (PO-M1). Whether
//! anything reads the copy, and as what, the `CMAC_CUT_DIAG` twin counter could not see.
//!
//! What it counts. Every depth texture whose twin was copied out at least once (at most 64, or
//! the raised cap with `CMAC_AMD_W0_COUNTERS`, `crate::amd_speed::twin_frame`; first seen first;
//! numbered `#n` in that order, not `cut diag twin`'s numbers)
//! has its uses counted where the layer notes them on a list (`crate::host::HostList::uses`, the
//! one place every title use of a host texture passes: shader views made readable by a draw or
//! dispatch, copy and resolve sources and destinations, clears, depth and render targets,
//! unordered access). By kind ([`Kind`]): shader reads, copy sources, read-only depth binds,
//! unordered access, other writes, other. Each kind also as "after an out": since the texture's
//! last copy out with no write use between, so a use that reads the bytes the copy moved
//! (recording order on the CPU; lists recorded on other threads may run in another order).
//!
//! A shader read noted while a draw or dispatch builds its stages' tables (`crate::draw`'s
//! `stage_lists`) is put to that stage's program (its hash), the render phase (as with
//! `CMAC_CARD_TIMES`) and graphics or compute: the readers, listed most first.
//!
//! What a count is: a use noted, not every draw. A list notes a texture's use once per draw that
//! asks it; a draw whose stage reads a table that stands since an earlier draw of the same list
//! (`crate::draw`'s `Steady`, a texture read standing until a texture of the list is written)
//! asks nothing again. So the readers and their phases are all seen (each reads at least once a
//! list), the counts are a lower bound of the draws. A read through a view the title placed in
//! another format over the texture's memory (an alias) is seen only as the alias's own texture,
//! not here.
//!
//! Every report (about 5 s): `twin readers` lines, one per depth texture with any use, with its
//! readers (at most [`MOST_READERS`]); the black box's `twin_readers` (998): `aux` the texture's
//! number for its counts, `aux` [`AUX_READER`] | number for each reader listed; and the metas
//! `gpu.twin_readers` (the switch) and `gpu.twin_readers.last` (the last window's readers of the
//! busiest texture).

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_TWIN_READERS";

/// Room for the depth textures counted: 64 are counted, or with `CMAC_AMD_W0_COUNTERS` on as well
/// (an AMD card) the raised cap of the speed plan's p09-s6 step 1 (`crate::amd_speed::twin_frame`:
/// 256, its last 16 slots kept for textures of 1920x1080 or more).
pub(crate) const MOST_DEPTHS: usize = crate::amd_speed::twin_frame::RAISED_DEPTHS;

/// Readers listed a texture a window.
pub(crate) const MOST_READERS: usize = 16;

/// `twin_readers`'s `aux` bit for a reader's event (the texture's number below it).
pub(crate) const AUX_READER: u16 = 0x100;

/// Whether the counter is on: the switch on an AMD card, one byte once known (1 off, 2 on).
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    let asked = cmac_core::switch::on(SWITCH);
    let on = parse(asked, asked && crate::hwinfo::amd_card());
    state.store(1 + u8::from(on), Relaxed);
    if on {
        tracing::info!("twin readers: the uses of depth textures behind their twins' copies out are counted (CMAC_TWIN_READERS, PO-M1; counters and logs only)");
    } else if asked {
        tracing::info!("twin readers: CMAC_TWIN_READERS is for AMD cards alone; off on this card");
    }
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta("gpu.twin_readers", if on { "on" } else { "off" });
    }
    on
}

/// The switch's value (`asked`) on a card (`amd`): off on any other card's.
fn parse(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// How a list uses a depth texture: what it asks (legacy D3D12 states).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// A shader view read (pixel or non-pixel shader resource), nothing written.
    Read = 0,
    /// A copy source.
    CopySource = 1,
    /// A read-only depth bind.
    DepthRead = 2,
    /// Unordered access (its twin's, `crate::resource::Twin`).
    Unordered = 3,
    /// Any other write: depth write (bind or clear), copy or resolve destination, render target.
    Write = 4,
    /// Anything else (the common state, a resolve source, ...).
    Other = 5,
}

const KINDS: usize = 6;

const RENDER_TARGET: u32 = 0x4;
const UNORDERED_ACCESS: u32 = 0x8;
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;
const SHADER_READ: u32 = 0x40 | 0x80;
const COPY_DEST: u32 = 0x400;
const COPY_SOURCE: u32 = 0x800;
const RESOLVE_DEST: u32 = 0x1000;

/// The kind of a use that asks `wanted`.
pub(crate) fn kind(wanted: u32) -> Kind {
    if wanted & UNORDERED_ACCESS != 0 {
        Kind::Unordered
    } else if wanted & (RENDER_TARGET | DEPTH_WRITE | COPY_DEST | RESOLVE_DEST) != 0 {
        Kind::Write
    } else if wanted & SHADER_READ != 0 {
        Kind::Read
    } else if wanted & COPY_SOURCE != 0 {
        Kind::CopySource
    } else if wanted & DEPTH_READ != 0 {
        Kind::DepthRead
    } else {
        Kind::Other
    }
}

impl Kind {
    fn writes(self) -> bool {
        matches!(self, Kind::Unordered | Kind::Write)
    }
}

/// A reader: the program's hash (0 not known), its render phase (255 none named), compute.
type Reader = (u64, u8, bool);

#[derive(Default)]
struct Depth {
    number: u32,
    width: u64,
    height: u32,
    format: u32,
    /// A stencil twin (copied through a buffer).
    stencil: bool,
    /// Not a depth texture: a big 10-bit colour target watched for its readers (p09-a0 for p04-a6,
    /// [`watch`], `CMAC_AMD_W0_COUNTERS` alone). Its "after an out" is after its last write.
    watched: bool,
    outs: u64,
    out_phases: [u64; 4],
    /// Since the last out, no write use.
    after_out: bool,
    /// Uses by kind, and of them after an out.
    uses: [u64; KINDS],
    after: [u64; KINDS],
    /// Shader reads by reader: all, after an out.
    readers: HashMap<Reader, [u64; 2]>,
}

static DEPTHS: Mutex<Option<HashMap<usize, Depth>>> = Mutex::new(None);

/// The textures counted, by their host texture's pointer, for a use's quick look without the
/// lock: [`KNOWN`] of them are set.
static KEYS: [AtomicUsize; MOST_DEPTHS] = [const { AtomicUsize::new(0) }; MOST_DEPTHS];
static KNOWN: AtomicUsize = AtomicUsize::new(0);

/// Frames presented since the last report.
static FRAMES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The draw or dispatch stage whose tables this thread builds: its pipeline, its translation
    /// (pointers, for the program's hash), compute; zero outside.
    static STAGE: Cell<(usize, usize, bool)> = const { Cell::new((0, 0, false)) };
}

/// While the guard lives, shader reads noted on this thread are the stage's (`crate::draw`'s
/// `stage_lists`, the switch on).
pub(crate) struct Staged((usize, usize, bool));

impl Drop for Staged {
    fn drop(&mut self) {
        STAGE.set(self.0);
    }
}

/// A draw's or dispatch's stage of `pipeline` (the title's object), translated as `t`, builds its
/// tables.
pub(crate) fn stage(pipeline: usize, t: &crate::pipeline::Translated, compute: bool) -> Staged {
    Staged(STAGE.replace((pipeline, std::ptr::from_ref(t) as usize, compute)))
}

/// The program of a stage ([`STAGE`]): its hash, 0 if not found.
fn program(pipeline: usize, t: usize) -> u64 {
    crate::pipeline::host_pipeline(pipeline as crate::object::This)
        .and_then(|p| p.stages.iter().find(|s| std::ptr::from_ref(s.translated()) as usize == t))
        .and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok())
        .unwrap_or(0)
}

fn set_phase(bits: &mut [u64; 4], phase: Option<u8>) {
    let p = usize::from(phase.unwrap_or(255));
    bits[p / 64] |= 1 << (p % 64);
}

fn phases_text(bits: &[u64; 4]) -> String {
    let p: Vec<String> = (0..256usize).filter(|&i| bits[i / 64] >> (i % 64) & 1 != 0).map(|i| i.to_string()).collect();
    if p.is_empty() { "none".to_owned() } else { p.join(",") }
}

/// `crate::host`'s `twin_copy` (the switch on): the copy out of `twin` into depth texture `depth`
/// was recorded (not left out idle).
pub(crate) fn out(depth: &crate::resource::HostTexture, twin: &crate::resource::Twin) {
    use windows::core::Interface;
    let key = depth.texture.as_raw() as usize;
    let phase = crate::cutdiag::phase();
    let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
    let depths = guard.get_or_insert_with(HashMap::new);
    let n = depths.len();
    let d = match depths.entry(key) {
        std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
        std::collections::hash_map::Entry::Vacant(v) => {
            use crate::amd_speed::twin_frame as cap;
            let raised = cap::raised();
            // (Not raised: the old rule, before the texture's query.)
            if !raised && n >= cap::cap(raised) {
                return;
            }
            // SAFETY: a plain query of a live texture.
            let desc = unsafe { depth.texture.GetDesc() };
            let big = cap::big(desc.Width, desc.Height);
            if !cap::admit(n, raised, big) {
                cap::turned_away(big);
                return;
            }
            if raised {
                cap::filter_add(key);
            }
            KEYS[n].store(key, Relaxed);
            KNOWN.store(n + 1, Relaxed);
            v.insert(Depth {
                number: n as u32,
                width: desc.Width,
                height: desc.Height,
                format: desc.Format.0 as u32,
                stencil: twin.through.is_some(),
                ..Depth::default()
            })
        }
    };
    d.outs += 1;
    set_phase(&mut d.out_phases, phase);
    d.after_out = true;
}

/// p09-a0 (`crate::amd_speed::twin_frame::census::made`, `CMAC_AMD_W0_COUNTERS` and the switch on):
/// a big 10-bit colour target was made (`texture` its host texture's pointer): counted beside the
/// depth textures, in the big slots of the raised cap, for who reads it after its last write (the
/// layer's own copies named, `crate::amd_speed::twin_frame::LayerReader`). A pointer counted before
/// (the texture before it released) starts again as this one.
pub(crate) fn watch(texture: usize, width: u64, height: u32, format: u32) {
    use crate::amd_speed::twin_frame as cap;
    if !on() || !cap::raised() {
        return;
    }
    let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
    let depths = guard.get_or_insert_with(HashMap::new);
    let n = depths.len();
    let fresh = |number| Depth { number, width, height, format, watched: true, ..Depth::default() };
    match depths.entry(texture) {
        std::collections::hash_map::Entry::Occupied(mut o) => {
            let number = o.get().number;
            o.insert(fresh(number));
        }
        std::collections::hash_map::Entry::Vacant(v) => {
            let big = cap::big(width, height);
            if !cap::admit(n, true, big) {
                cap::turned_away(big);
                return;
            }
            cap::filter_add(texture);
            KEYS[n].store(texture, Relaxed);
            KNOWN.store(n + 1, Relaxed);
            v.insert(fresh(n as u32));
        }
    }
}

/// `crate::host::HostList::uses` (the switch on): host texture `texture` (its pointer) is used on a
/// list as `wanted` asks.
#[inline]
pub(crate) fn used(texture: usize, wanted: u32) {
    use crate::amd_speed::twin_frame as cap;
    if cap::raised() && !cap::filter_may(texture) {
        return;
    }
    let known = KNOWN.load(Relaxed);
    if !KEYS[..known].iter().any(|k| k.load(Relaxed) == texture) {
        return;
    }
    noted(texture, wanted);
}

#[cold]
fn noted(texture: usize, wanted: u32) {
    let kind = kind(wanted);
    let (pipeline, t, compute) = STAGE.get();
    let phase = crate::cutdiag::phase();
    let reader = (kind == Kind::Read && pipeline != 0).then(|| (program(pipeline, t), phase.unwrap_or(255), compute));
    // (p09-a0, `CMAC_AMD_W0_COUNTERS`: a copy of the layer's own named as its reader; 0 while off.)
    let layer = crate::amd_speed::twin_frame::layer_now();
    let reader = reader.or_else(|| (layer != 0 && kind == Kind::CopySource).then(|| (layer, phase.unwrap_or(255), false)));
    let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(d) = guard.as_mut().and_then(|m| m.get_mut(&texture)) else { return };
    count(d, kind, reader);
}

fn count(d: &mut Depth, kind: Kind, reader: Option<Reader>) {
    let after = d.after_out && !kind.writes();
    d.uses[kind as usize] += 1;
    d.after[kind as usize] += u64::from(after);
    // (A copy source is a reader only when named: a layer copy's, p09-a0; never while it is off.)
    if kind == Kind::Read || (kind == Kind::CopySource && reader.is_some()) {
        let r = d.readers.entry(reader.unwrap_or((0, 255, false))).or_default();
        r[0] += 1;
        r[1] += u64::from(after);
    }
    if kind.writes() {
        // (A watched 10-bit target: what is read after its last write is what that write made.)
        d.after_out = d.watched;
    }
}

/// A title present (`crate::host`'s frame meter).
#[inline(always)]
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// The readers most first (then by program), at most [`MOST_READERS`].
fn listed(d: &Depth) -> Vec<(Reader, [u64; 2])> {
    let mut r: Vec<_> = d.readers.iter().map(|(&k, &v)| (k, v)).collect();
    r.sort_by(|a, b| b.1[0].cmp(&a.1[0]).then(a.0.cmp(&b.0)));
    r.truncate(MOST_READERS);
    r
}

fn readers_text(r: &[(Reader, [u64; 2])], frames: u64) -> String {
    let f = frames.max(1) as f64;
    let mut s = String::new();
    for ((program, phase, compute), [all, after]) in r {
        let _ = write!(
            s,
            " {} phase {} {} {:.2} ({:.2} after an out);",
            if *program == 0 {
                "(no stage)".to_owned()
            } else if let Some(name) = crate::amd_speed::twin_frame::layer_name(*program) {
                name.to_owned()
            } else {
                format!("{program:016x}")
            },
            if *phase == 255 { "none".to_owned() } else { phase.to_string() },
            if *compute { "compute" } else { "graphics" },
            *all as f64 / f,
            *after as f64 / f,
        );
    }
    if s.is_empty() { " none".to_owned() } else { s }
}

fn line(d: &Depth, frames: u64) -> String {
    if d.watched {
        return watched_line(d, frames);
    }
    let f = frames.max(1) as f64;
    let k = |i: Kind| (d.uses[i as usize] as f64 / f, d.after[i as usize] as f64 / f);
    let (read, read_after) = k(Kind::Read);
    let (copy, copy_after) = k(Kind::CopySource);
    let (depth, depth_after) = k(Kind::DepthRead);
    let (other, other_after) = k(Kind::Other);
    format!(
        "twin readers (PO-M1, CMAC_TWIN_READERS) depth #{} {}x{} format {} {} over {frames} frames, a frame: {:.2} copies \
         out of the twin (phases {}); uses noted (after an out with no write between): shader reads {read:.2} \
         ({read_after:.2}), copy sources {copy:.2} ({copy_after:.2}), read-only depth binds {depth:.2} ({depth_after:.2}), \
         other {other:.2} ({other_after:.2}); unordered access {:.2}, other writes {:.2}; shader readers by program, \
         phase, queue, a frame:{}",
        d.number,
        d.width,
        d.height,
        d.format,
        if d.stencil { "stencil twin" } else { "colour twin" },
        d.outs as f64 / f,
        phases_text(&d.out_phases),
        d.uses[Kind::Unordered as usize] as f64 / f,
        d.uses[Kind::Write as usize] as f64 / f,
        readers_text(&listed(d), frames),
    )
}

/// A watched 10-bit target's line (p09-a0, for p04-a6): its uses and its readers, named the layer's
/// copies among them, "after" being after its last write.
fn watched_line(d: &Depth, frames: u64) -> String {
    let f = frames.max(1) as f64;
    let k = |i: Kind| (d.uses[i as usize] as f64 / f, d.after[i as usize] as f64 / f);
    let (read, read_after) = k(Kind::Read);
    let (copy, copy_after) = k(Kind::CopySource);
    let (other, other_after) = k(Kind::Other);
    format!(
        "twin readers (p09-a0, CMAC_AMD_W0_COUNTERS) 10-bit target #{} {}x{} format {} over {frames} frames, a frame: \
         writes {:.2} (render target, copy or resolve destination), unordered access {:.2}; uses noted (after its last \
         write): shader reads {read:.2} ({read_after:.2}), copy sources {copy:.2} ({copy_after:.2}), other {other:.2} \
         ({other_after:.2}); readers by program (the layer's copies named), phase, queue, a frame:{}",
        d.number,
        d.width,
        d.height,
        d.format,
        d.uses[Kind::Write as usize] as f64 / f,
        d.uses[Kind::Unordered as usize] as f64 / f,
        readers_text(&listed(d), frames),
    )
}

/// The black box's `twin_readers` (998) for one texture: copies out, shader reads, of them after an
/// out ×10 a frame, the frames; copy sources, of them after an out, read-only depth binds, other
/// uses ×10 a frame; unordered access, other writes ×10 a frame, the readers seen, bit 0 a stencil
/// twin; width, height, host format, the texture's number (16 bits each, highest first).
fn event(d: &Depth, frames: u64) -> [u64; 4] {
    use crate::cutdiag::{pack16, x10};
    let u = |i: Kind| x10(d.uses[i as usize], frames);
    [
        pack16([x10(d.outs, frames), u(Kind::Read), x10(d.after[Kind::Read as usize], frames), frames]),
        pack16([u(Kind::CopySource), x10(d.after[Kind::CopySource as usize], frames), u(Kind::DepthRead), u(Kind::Other)]),
        pack16([u(Kind::Unordered), u(Kind::Write), d.readers.len() as u64, u64::from(d.stencil) | u64::from(d.watched) << 1]),
        pack16([d.width, u64::from(d.height), u64::from(d.format), u64::from(d.number)]),
    ]
}

/// A reader's `twin_readers` (998, `aux` [`AUX_READER`] | the texture's number): the program; its
/// phase (255 none named), 1 for compute, its shader reads and of them after an out ×10 a frame
/// (16 bits each, highest first); the frames; 0.
fn reader_event(r: &(Reader, [u64; 2]), frames: u64) -> [u64; 4] {
    use crate::cutdiag::{pack16, x10};
    let ((program, phase, compute), [all, after]) = *r;
    [program, pack16([u64::from(phase), u64::from(compute), x10(all, frames), x10(after, frames)]), frames, 0]
}

/// Every second from the host's report; every 5 s: each texture's line and events.
pub(crate) fn report() {
    if !on() {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let frames = FRAMES.swap(0, Relaxed);
    if frames == 0 {
        return;
    }
    let bb = mudskipper_blackbox::running();
    let mut out: Vec<(u32, String, [u64; 4], Vec<(Reader, [u64; 2])>, u64)> = Vec::new();
    {
        let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(depths) = guard.as_mut() else { return };
        {
            use crate::amd_speed::twin_frame as cap;
            let big = depths.values().filter(|d| cap::big(d.width, d.height)).count();
            cap::cap_report(depths.len(), big, frames);
        }
        for d in depths.values_mut() {
            let all: u64 = d.uses.iter().sum::<u64>() + d.outs;
            if all > 0 {
                out.push((d.number, line(d, frames), event(d, frames), listed(d), all));
            }
            // (The window's counts start again; whether an out stands stays.)
            *d = Depth {
                number: d.number,
                width: d.width,
                height: d.height,
                format: d.format,
                stencil: d.stencil,
                watched: d.watched,
                after_out: d.after_out,
                ..Depth::default()
            };
        }
    }
    out.sort_by_key(|o| o.0);
    for (number, line, event, readers, _) in &out {
        crate::overlay::record::logged("TWINREAD", line.clone());
        if bb {
            let n = (*number).min(0xFF) as u16;
            crate::blackbox::note_twin_readers(n, *event);
            for r in readers {
                crate::blackbox::note_twin_readers(AUX_READER | n, reader_event(r, frames));
            }
        }
    }
    if bb && let Some((number, _, _, readers, _)) = out.iter().max_by_key(|o| o.4) {
        mudskipper_blackbox::set_meta(
            "gpu.twin_readers.last",
            &format!("depth #{number} over {frames} frames:{}", readers_text(readers, frames)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_off_unless_asked_and_on_amd() {
        assert!(!parse(false, true));
        assert!(!parse(true, false));
        assert!(parse(true, true));
    }

    #[test]
    fn uses_are_kinds_by_what_they_ask() {
        assert_eq!(kind(0x40), Kind::Read);
        assert_eq!(kind(0x80), Kind::Read);
        assert_eq!(kind(0xC0), Kind::Read);
        assert_eq!(kind(0x800), Kind::CopySource);
        assert_eq!(kind(0x20), Kind::DepthRead);
        assert_eq!(kind(0x8), Kind::Unordered);
        assert_eq!(kind(0x10), Kind::Write);
        assert_eq!(kind(0x400), Kind::Write);
        assert_eq!(kind(0x1000), Kind::Write);
        assert_eq!(kind(0x4), Kind::Write);
        // (A read with a write asked together is the write.)
        assert_eq!(kind(0x40 | 0x10), Kind::Write);
        assert_eq!(kind(0), Kind::Other);
    }

    #[test]
    fn reads_after_an_out_end_at_a_write() {
        let mut d = Depth { after_out: true, width: 3840, height: 2160, format: 39, outs: 10, ..Depth::default() };
        let a = (0x1234_u64, 15_u8, false);
        let b = (0x5678_u64, 15_u8, true);
        count(&mut d, Kind::Read, Some(a));
        count(&mut d, Kind::Read, Some(a));
        count(&mut d, Kind::CopySource, None);
        count(&mut d, Kind::Unordered, None);
        count(&mut d, Kind::Read, Some(b));
        count(&mut d, Kind::Read, None);
        assert_eq!(d.uses[Kind::Read as usize], 4);
        assert_eq!(d.after[Kind::Read as usize], 2);
        assert_eq!(d.after[Kind::CopySource as usize], 1);
        assert_eq!(d.after[Kind::Unordered as usize], 0);
        assert!(!d.after_out);
        assert_eq!(d.readers[&a], [2, 2]);
        assert_eq!(d.readers[&b], [1, 0]);
        assert_eq!(d.readers[&(0, 255, false)], [1, 0]);
        let l = line(&d, 10);
        assert!(l.contains("depth #0 3840x2160 format 39 colour twin over 10 frames, a frame: 1.00 copies out"), "{l}");
        assert!(l.contains("shader reads 0.40 (0.20)"), "{l}");
        assert!(l.contains("0000000000001234 phase 15 graphics 0.20 (0.20 after an out);"), "{l}");
        assert!(l.contains("0000000000005678 phase 15 compute 0.10 (0.00 after an out);"), "{l}");
        assert!(l.contains("(no stage) phase none graphics 0.10"), "{l}");
        let e = event(&d, 10);
        assert_eq!(e[0], pack(&[10, 4, 2, 10]));
        assert_eq!(e[2] >> 16 & 0xFFFF, 3);
        assert_eq!(e[3], pack(&[3840, 2160, 39, 0]));
        let r = reader_event(&listed(&d)[0], 10);
        assert_eq!(r[0], 0x1234);
        assert_eq!(r[1], pack(&[15, 0, 2, 2]));
    }

    fn pack(v: &[u64; 4]) -> u64 {
        crate::cutdiag::pack16(*v)
    }

    #[test]
    fn readers_are_listed_most_first_and_bounded() {
        let mut d = Depth::default();
        for p in 0..(MOST_READERS as u64 + 4) {
            d.readers.insert((p + 1, 15, false), [p, 0]);
        }
        let l = listed(&d);
        assert_eq!(l.len(), MOST_READERS);
        assert_eq!(l[0].0.0, MOST_READERS as u64 + 4);
        assert_eq!(readers_text(&[], 1), " none");
    }

    #[test]
    fn a_watched_target_counts_its_reads_after_its_last_write_and_names_layer_copies() {
        let fg = crate::amd_speed::twin_frame::LayerReader::PresentCopy.program();
        let mut d = Depth { watched: true, width: 3840, height: 2160, format: 24, ..Depth::default() };
        count(&mut d, Kind::Read, Some((0xaa, 70, false)));
        count(&mut d, Kind::Write, None);
        count(&mut d, Kind::Read, Some((0xbb, 70, false)));
        count(&mut d, Kind::CopySource, Some((fg, 255, false)));
        // (An unnamed copy source is no reader, as before.)
        count(&mut d, Kind::CopySource, None);
        assert!(d.after_out);
        assert_eq!(d.after[Kind::Read as usize], 1);
        assert_eq!(d.after[Kind::CopySource as usize], 2);
        assert_eq!(d.readers[&(0xaa, 70, false)], [1, 0]);
        assert_eq!(d.readers[&(fg, 255, false)], [1, 1]);
        assert_eq!(d.readers.len(), 3);
        let l = line(&d, 1);
        assert!(l.starts_with("twin readers (p09-a0, CMAC_AMD_W0_COUNTERS) 10-bit target #0 3840x2160 format 24"), "{l}");
        assert!(l.contains("(layer: the present's copy) phase none graphics 1.00 (1.00 after an out);"), "{l}");
        assert_eq!(event(&d, 1)[2] & 0xFFFF, 2);
    }

    #[test]
    fn off_a_copy_source_is_no_reader_and_a_depth_write_ends_after_out() {
        let mut d = Depth { after_out: true, ..Depth::default() };
        count(&mut d, Kind::CopySource, None);
        assert!(d.readers.is_empty());
        count(&mut d, Kind::Write, None);
        assert!(!d.after_out);
        // (Not watched while off: nothing is added.)
        watch(0xF00D_0000, 3840, 2160, 24);
        let guard = DEPTHS.lock().unwrap();
        assert!(guard.as_ref().is_none_or(|m| !m.contains_key(&0xF00D_0000)));
    }

    #[test]
    fn a_use_of_a_texture_not_counted_is_left_at_the_quick_look() {
        // (No texture counted in this test's process at this key.)
        used(0xDEAD_0000, 0x40);
        let guard = DEPTHS.lock().unwrap();
        assert!(guard.as_ref().is_none_or(|m| !m.contains_key(&0xDEAD_0000)));
    }
}
