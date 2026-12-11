//! Diagnostics (`MUD_VOLUME_WRITERS=1`; off; `=all`: textures of any
//! dimension, not only 3D ones): what writes the memory of the 3D textures
//! whose host copies were filled from memory that reads as zeros.
//!
//! The title's per-vertex ambient (irradiance) volumes, 3D RGBA8 textures its
//! transform and skinning stages read, were filled so: cars black on their
//! shaded sides, and back (Tests 31 and 32, with `MUD_HOME_GPU=0` too). What
//! writes them was not among what was looked at: a list's copy, a file or
//! DirectStorage read, a shader's write, or the title's own processor.
//!
//! A texture is noted the first time an upload into its host copy reads
//! zeros ([`upload`]). Every write into title memory this build hears of is
//! kept, in a ring per kind ([`wrote`]): the title's writes as
//! `crate::draw`'s `TitleWrite` names them (copies at submission, read
//! backs, textures back, shader writes copied back, file and DirectStorage
//! reads, notices to the texture pass), the lists' commands that write
//! memory (copies, clears, writes by address: `crate::list`'s
//! `write_watch`), and the unordered views draws and dispatches bind (in
//! tables, and at the root), with the program. A noted texture's line says
//! what wrote its memory before, as the rings hold it (by kind: how many,
//! the first and the last), how many of its pages the write journal saw
//! written (the title's own processor), and whether its memory is the GPU's
//! alone, in a claim (`MUD_HOME_GPU`) or a render target's. From then the
//! first write of each kind into it is said, and each time its uploads turn
//! from zeros to filled or back, with what wrote it in between. A line every
//! ten seconds sums it up.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE3D, ID3D12Resource};

/// Writes kept of each kind ([`wrote`]).
const RING: usize = 1 << 15;
/// Textures noted at the most (with their other mappings).
const MOST: usize = 1 << 14;
/// Lines said of each sort in ten seconds: textures noted (each line looks
/// through all the rings), turns, first writes. By window, not for the run:
/// a cold start's loading took every line of the run before (the run of
/// 2026-12-11 00:42, 256 of each within its first 35 s), and a drive is told
/// throughout.
const SAY_WINDOW: [u64; 3] = [16, 48, 32];

/// Whether a line of sort `sort` ([`SAY_WINDOW`]) is said: not more than its
/// share in the current ten seconds.
fn may_say(sort: usize) -> bool {
    static WINDOW: AtomicU64 = AtomicU64::new(u64::MAX);
    static SAID: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let now = crate::host::now_ms() / 10_000;
    let was = WINDOW.load(Relaxed);
    if now != was && WINDOW.compare_exchange(was, now, Relaxed, Relaxed).is_ok() {
        for said in &SAID {
            said.store(0, Relaxed);
        }
    }
    SAID.get(sort).is_some_and(|n| n.fetch_add(1, Relaxed) < SAY_WINDOW[sort])
}

/// What wrote, after the six of `crate::draw`'s `TitleWrite` (0 to 5): one
/// of a list's commands that write memory.
pub(crate) const LIST: u8 = 6;
/// An unordered view a draw's or dispatch's table binds.
pub(crate) const TABLE_UAV: u8 = 7;
/// A root unordered view a draw or dispatch binds.
pub(crate) const ROOT_UAV: u8 = 8;
/// An unordered view the title writes into a view heap's slot (programs may
/// take it from the heap by index, with no table naming it).
pub(crate) const HEAP_UAV: u8 = 9;
const KINDS: usize = 10;

/// `MUD_VOLUME_WRITERS`: 0 off, 1 3D textures, 2 all.
fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        if std::env::var("MUD_VOLUME_WRITERS").is_ok_and(|v| v.trim() == "all") {
            2
        } else {
            u8::from(crate::switch::on("MUD_VOLUME_WRITERS"))
        }
    })
}

/// Whether the writers of textures filled from zeros are looked for
/// (`MUD_VOLUME_WRITERS`).
pub(crate) fn on() -> bool {
    mode() != 0
}

fn kind_name(kind: u8) -> &'static str {
    match kind {
        LIST => "a list command",
        TABLE_UAV => "an unordered view a table binds",
        ROOT_UAV => "a root unordered view",
        HEAP_UAV => "an unordered view written into a view heap slot",
        k => crate::draw::TITLE_WRITE_NAMES.get(usize::from(k)).copied().unwrap_or("?"),
    }
}

/// The name `crate::list`'s `write_watch` gives a command, kept.
pub(crate) fn command_name(what: &str) -> &'static str {
    const NAMES: [&str; 7] = [
        "CopyBufferRegion",
        "CopyResource",
        "CopyTextureRegion",
        "ClearRenderTargetView",
        "CopyMemory",
        "WriteValue32",
        "WriteValue64",
    ];
    NAMES.iter().find(|&&n| n == what).copied().unwrap_or("a list command")
}

#[derive(Clone, Copy)]
struct Write {
    start: u64,
    len: u64,
    frame: u64,
    what: &'static str,
    /// The program that binds the view (its hash's first 16 digits; 0: not
    /// known), and the host texture it writes (0: none, or not known).
    program: u64,
    host: usize,
}

impl Write {
    fn text(&self, copy: usize) -> String {
        format!(
            "{} at {:#x} ({} bytes) in frame {}{}{}",
            self.what,
            self.start,
            self.len,
            self.frame,
            if self.program != 0 { format!(" by {:016x}", self.program) } else { String::new() },
            match self.host {
                0 => "",
                h if h == copy => ", into this texture's own host copy",
                _ => ", into another host texture",
            }
        )
    }
}

/// A texture an upload filled from zeros ([`upload`]).
struct Volume {
    end: u64,
    /// For another address the runtime shows the same pages at: where the
    /// noted texture itself starts (0: this is the texture's own).
    of: u64,
    /// The host copy of the first such upload.
    copy: usize,
    /// Width, height, depth or layers, format, levels.
    shape: [u64; 5],
    /// The frame it was noted in.
    noted: u64,
    /// Uploads from zeros, and from memory filled.
    uploads: [u64; 2],
    /// Whether the last upload read zeros; how often that turned; the frame
    /// and the writes counted when it last did.
    zero: bool,
    turns: u64,
    turned: u64,
    counts_then: [u64; KINDS],
    /// Writes of each kind since it was noted, and the first.
    counts: [u64; KINDS],
    firsts: [Option<Write>; KINDS],
    /// The frame of the latest write of each kind into it (0: none).
    last: [u64; KINDS],
    /// Passes that held its upload back since the last turn: as a read was
    /// on its way, and as nothing had written its memory yet
    /// (`crate::landref`).
    held: [u64; 2],
}

/// The upload of the texture whose memory starts at `at` was held back by
/// `crate::landref` (`why`: 0 a read on its way, 1 memory nothing wrote
/// yet): counted for its next turn.
pub(crate) fn held(at: u64, why: usize) {
    if !on() {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = state.volumes.get_mut(&at).and_then(|v| v.held.get_mut(why)) {
        *n += 1;
    }
}

struct State {
    rings: [VecDeque<Write>; KINDS],
    volumes: BTreeMap<u64, Volume>,
    /// First writes of a kind into a noted texture, to say: its start, the
    /// kind.
    pending: Vec<(u64, u8)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    rings: [const { VecDeque::new() }; KINDS],
    volumes: BTreeMap::new(),
    pending: Vec::new(),
});

/// Title memory `[at, at + len)` was written by `kind` (or is to be: a
/// command recorded, a view bound): kept in its ring, and counted for the
/// noted textures it overlaps. `what` names it; `program` and `host` as
/// [`Write`] keeps them. Locks one mutex of its own and calls nothing else:
/// notices come with the runtime's locks held. What is to be said is said by
/// [`upload`] and [`table_uav`].
pub(crate) fn wrote(kind: u8, at: u64, len: u64, what: &'static str, program: u64, host: usize) {
    if len == 0 || at == 0 || usize::from(kind) >= KINDS || !on() {
        return;
    }
    let write = Write { start: at, len, frame: crate::frame::current(), what, program, host };
    let end = at.saturating_add(len);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let State { rings, volumes, pending } = &mut *state;
    let ring = &mut rings[usize::from(kind)];
    if ring.len() >= RING {
        ring.pop_front();
    }
    ring.push_back(write);
    // (Noted textures do not overlap each other but where views of one
    // memory differ: the nearest few below the end are enough.)
    for (&start, v) in volumes.range_mut(..end).rev().take(16) {
        if v.end <= at {
            continue;
        }
        let k = usize::from(kind);
        v.counts[k] += 1;
        v.last[k] = write.frame;
        if v.firsts[k].is_none() {
            v.firsts[k] = Some(write);
            if pending.len() < 1024 {
                pending.push((start, kind));
            }
        }
    }
}

/// `MUD_DUMP_TINY=1` (diagnostics; off): tiny textures (at most 4x4 texels)
/// uploaded are dumped ([`tiny`]): the layout the upload detiles them with,
/// where it reads each slice, and the bytes their 64 KiB hold that are not
/// zero, with their offsets; again whenever those bytes change (looked at
/// about once a second). The title's 1x1 defaults (the ambient volume, the
/// cubes the car paint and the shadows read) uploaded zeros although the
/// write journal saw their page written (2026-12-11): whether the bytes lie
/// where the upload does not read, come later, or are zeros.
pub(crate) fn dump_tiny_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_DUMP_TINY"))
}

/// The tiny textures [`tiny`] dumped, by address: the bytes looked at, the
/// digest of the last dump, when it was first seen and last looked at (ms),
/// and how many dumps.
struct Tiny {
    len: usize,
    digest: u64,
    first_ms: u64,
    looked_ms: u64,
    dumps: u32,
}

static TINIES: Mutex<BTreeMap<usize, Tiny>> = Mutex::new(BTreeMap::new());

/// Tiny textures dumped at the most, and dumps of one.
const TINY_MOST: usize = 64;
const TINY_DUMPS: u32 = 8;

/// The bytes of title memory `[at, at + len)` that are not zero, as runs
/// (gaps under 16 bytes joined): offset, length and the first 16 bytes; at
/// most 24 runs; and a digest of all of it.
fn nonzero_runs(at: usize, len: usize) -> (u64, Vec<String>, usize) {
    let mut bytes = vec![0u8; len];
    let got = crate::host::read_there(at as *const u8, &mut bytes);
    let digest = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3));
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, &b) in bytes.iter().enumerate() {
        if b == 0 {
            continue;
        }
        match runs.last_mut() {
            Some((_, end)) if i < *end + 16 => *end = i + 1,
            _ => runs.push((i, i + 1)),
        }
    }
    let n = runs.len();
    let text = runs
        .iter()
        .take(24)
        .map(|&(s, e)| {
            let head: Vec<String> = bytes[s..e.min(s + 16)].iter().map(|b| format!("{b:02x}")).collect();
            format!("+{s:#x} ({} B: {})", e - s, head.join(" "))
        })
        .collect();
    (if got == len { digest } else { digest ^ 1 }, text, n)
}

/// An upload of a texture at `memory` (`read` bytes) was recorded, detiled
/// with `layout`, its memory read as zeros (`zero`) or not
/// (`MUD_DUMP_TINY`): a tiny one is dumped the first time, and looked at
/// again by [`tiny_look`].
pub(crate) fn tiny(memory: usize, read: usize, layout: &mudskipper_formats::texture::Layout, zero: bool) {
    if !dump_tiny_on() {
        return;
    }
    // (Uploads come all the time: those dumped are looked at again here.)
    tiny_look();
    let d = &layout.desc;
    if memory == 0 || d.width > 4 || d.height > 4 {
        return;
    }
    let len = (layout.size.max(64 << 10) as usize).min(256 << 10);
    {
        let mut tinies = TINIES.lock().unwrap_or_else(|e| e.into_inner());
        if tinies.contains_key(&memory) || tinies.len() >= TINY_MOST {
            return;
        }
        let now = crate::host::now_ms();
        tinies.insert(memory, Tiny { len, digest: 0, first_ms: now, looked_ms: now, dumps: 0 });
    }
    // Where the upload reads the first element of each slice (as a
    // console address, not yet the host's: `Layout::offset`), and the mips.
    let slices: Vec<String> = (0..layout.slices.min(12))
        .map(|z| match layout.offset(0, 0, 0, z) {
            Ok(o) => format!("{o:#x}"),
            Err(e) => format!("{e:?}"),
        })
        .collect();
    let mips: Vec<String> = layout
        .mips
        .iter()
        .map(|m| format!("{}x{}x{} at {:#x}{}", m.width, m.height, m.depth, m.offset, m.tail.map_or(String::new(), |t| format!(" tail +{:#x} ({},{})", t.offset, t.x, t.y))))
        .collect();
    tracing::warn!(
        address = format_args!("{memory:#x}"),
        read,
        uploaded_zeros = zero,
        dimension = ?d.dimension,
        width = d.width,
        height = d.height,
        depth_or_layers = d.depth,
        levels = d.mips,
        element_bytes = d.element_bytes,
        swizzle = d.swizzle.0,
        addressable = layout.addressable(),
        size = layout.size,
        slice_size = layout.slice_size,
        slices = layout.slices,
        block = ?layout.block,
        first_element_of_each_slice = ?slices,
        mips = ?mips,
        frame = crate::frame::current(),
        "a tiny texture is uploaded: its layout as the upload detiles it (MUD_DUMP_TINY)"
    );
    tiny_dump(memory, "at its first upload");
}

/// Dumps the bytes of the tiny texture at `memory` that are not zero, and
/// keeps their digest.
fn tiny_dump(memory: usize, when: &str) {
    let len = {
        let tinies = TINIES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = tinies.get(&memory) else { return };
        t.len
    };
    let (digest, runs, n) = nonzero_runs(memory, len);
    let since_ms = {
        let mut tinies = TINIES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = tinies.get_mut(&memory) else { return };
        t.digest = digest;
        t.dumps += 1;
        crate::host::now_ms().saturating_sub(t.first_ms)
    };
    tracing::warn!(
        address = format_args!("{memory:#x}"),
        when,
        since_ms,
        frame = crate::frame::current(),
        bytes_looked_at = len,
        runs_not_zero = n,
        runs = ?runs,
        "a tiny texture's memory, the bytes that are not zero (MUD_DUMP_TINY)"
    );
}

/// Looks at the tiny textures [`tiny`] dumped, about once a second: one whose
/// bytes changed is dumped again (at most [`TINY_DUMPS`] times).
fn tiny_look() {
    if !dump_tiny_on() {
        return;
    }
    let now = crate::host::now_ms();
    let due: Vec<(usize, usize, u64)> = {
        let mut tinies = TINIES.lock().unwrap_or_else(|e| e.into_inner());
        tinies
            .iter_mut()
            .filter(|(_, t)| t.dumps < TINY_DUMPS && now.saturating_sub(t.looked_ms) >= 1_000)
            .map(|(&at, t)| {
                t.looked_ms = now;
                (at, t.len, t.digest)
            })
            .collect()
    };
    for (at, len, digest) in due {
        let (now_digest, _, _) = nonzero_runs(at, len);
        if now_digest != digest {
            tiny_dump(at, "changed since the last dump");
        }
    }
}

/// [`wrote`] for a command of a list (`crate::list`'s `write_watch`).
pub(crate) fn command(what: &str, at: u64, len: u64) {
    if on() {
        wrote(LIST, at, len, command_name(what), 0, 0);
    }
}

/// The program whose tables this thread goes through, as [`Write`] keeps it.
fn program_now() -> u64 {
    crate::descriptor::host::program_now()
}

/// A draw's or dispatch's table binds the unordered view `view`: what it
/// spans of title memory is noted as written ([`wrote`]).
pub(crate) fn table_uav(view: &crate::descriptor::View) {
    if on() {
        uav(view, TABLE_UAV, program_now());
    }
}

/// The title writes the unordered view `view` into a view heap's slot
/// (`crate::descriptor`'s `create_uav`, `create_placed_uav`): what it spans
/// of title memory is noted as written ([`wrote`]); a program may take it
/// from the heap by index and write through it with no table naming it.
pub(crate) fn heap_uav(view: &crate::descriptor::View) {
    if on() {
        uav(view, HEAP_UAV, 0);
    }
}

/// [`wrote`] for the title memory unordered view `view` spans, as `kind`.
fn uav(view: &crate::descriptor::View, kind: u8, program: u64) {
    use crate::descriptor::View;
    let (at, len, host) = match view {
        View::Unordered(r, _, _) => {
            let r = *r as crate::object::This;
            if let Some((data, len)) = crate::resource::buffer_bytes(r) {
                (data as u64, len, 0)
            } else if let Some((at, desc)) = crate::resource::texture_memory(r) {
                // SAFETY: 56 bytes in the description's layout.
                let words = unsafe { std::ptr::from_ref(&desc).cast::<[u32; 14]>().read_unaligned() };
                let host = crate::resource::host_copy(r).map_or(0, |c| windows::core::Interface::as_raw(&c.texture) as usize);
                (at as u64, crate::resource::placed_bytes(&words).unwrap_or(1), host)
            } else {
                return;
            }
        }
        View::Placed(true, resource, desc) => {
            let at = u64::from(desc[10]) | u64::from(desc[11]) << 32;
            let len = if resource[0] == 1 {
                u64::from(resource[4]) | u64::from(resource[5]) << 32
            } else {
                crate::resource::placed_bytes(resource).unwrap_or(1)
            };
            (at, len, 0)
        }
        _ => return,
    };
    wrote(kind, at, len, kind_name(kind), program, host);
    say();
}

/// A draw or dispatch binds a root unordered view of title memory `[at, at
/// + len)` (all that is left of its buffer), which its shader writes if
/// `writes` (copied back then).
pub(crate) fn root_uav(at: u64, len: u64, writes: bool) {
    if on() {
        let what = if writes { "a root unordered view the shader writes (copied back)" } else { "a root unordered view" };
        wrote(ROOT_UAV, at, len, what, program_now(), 0);
    }
}

/// Of the writes the rings hold into `[start, end)`, by kind: how many, the
/// first and the last.
type Before = [(u64, Option<Write>, Option<Write>); KINDS];

fn before(rings: &[VecDeque<Write>; KINDS], start: u64, end: u64) -> Before {
    let mut found: Before = [(0, None, None); KINDS];
    for (ring, f) in rings.iter().zip(&mut found) {
        for w in ring {
            if w.start < end && w.start.saturating_add(w.len) > start {
                f.0 += 1;
                if f.1.is_none() {
                    f.1 = Some(*w);
                }
                f.2 = Some(*w);
            }
        }
    }
    found
}

/// What the rings reach back to: the oldest frame each holds, as text.
fn reach(rings: &[VecDeque<Write>; KINDS]) -> String {
    let frames: Vec<String> = rings
        .iter()
        .enumerate()
        .filter_map(|(k, r)| r.front().map(|w| format!("{} from frame {}", kind_name(k as u8), w.frame)))
        .collect();
    frames.join(", ")
}

/// Writes by kind since `then` (all: zeros), as text; "none" if none.
fn since(counts: &[u64; KINDS], then: &[u64; KINDS]) -> String {
    let parts: Vec<String> = counts
        .iter()
        .zip(then)
        .enumerate()
        .filter(|(_, (n, t))| *n > *t)
        .map(|(k, (n, t))| format!("{} {}", n - t, kind_name(k as u8)))
        .collect();
    if parts.is_empty() { "none".to_owned() } else { parts.join(", ") }
}

/// An upload into host copy `texture` was recorded from title memory
/// `[memory, memory + read)`, which reads as zeros (`zero`) or not
/// (`crate::draw::zero_sample`), or whose largest level does (`largest`,
/// `crate::draw::zero_largest`: a sharper level streamed in before its bytes
/// landed). The first such upload of a 3D texture (of any with `=all`) notes
/// it.
pub(crate) fn upload(texture: &ID3D12Resource, memory: usize, read: usize, zero: bool, largest: bool) {
    if !on() || memory == 0 || read == 0 {
        return;
    }
    // (Told apart in what is said; counted as zeros alike.)
    let partly = !zero && largest;
    let zero = zero || largest;
    let reads = if partly { "its largest level zeros (black)" } else if zero { "zeros (black)" } else { "filled" };
    // The latest file or DirectStorage read into it, and how many frames
    // before this upload (negative: none noted).
    let landed = crate::draw::kernel_read_frame(memory, read);
    let (start, end) = (memory as u64, memory.saturating_add(read) as u64);
    let frame = crate::frame::current();
    let copy = windows::core::Interface::as_raw(texture) as usize;
    // A noted one: counted, and a turn said.
    let turn = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        match state.volumes.get_mut(&start) {
            Some(v) => {
                v.uploads[usize::from(!zero)] += 1;
                if v.zero != zero {
                    let was = v.turned;
                    let between = since(&v.counts, &v.counts_then);
                    v.zero = zero;
                    v.turns += 1;
                    v.turned = frame;
                    v.counts_then = v.counts;
                    // (Frames since the latest read landed in its own
                    // memory and the latest notice there; holds since the
                    // last turn.)
                    let ago = |k: u8| Some(v.last[usize::from(k)]).filter(|&f| f != 0).map(|f| frame.saturating_sub(f));
                    let since_writes = (ago(crate::draw::TitleWrite::KernelRead as u8), ago(crate::draw::TitleWrite::Notice as u8));
                    let held = std::mem::take(&mut v.held);
                    Some((v.shape, was, between, v.turns, v.uploads, since_writes, held))
                } else {
                    drop(state);
                    say();
                    return;
                }
            }
            None if zero => None,
            None => {
                drop(state);
                say();
                return;
            }
        }
    };
    if let Some((shape, was, between, turns, uploads, (since_landing, since_notice), held)) = turn {
        if may_say(1) {
            // (The title's own processor: pages the journal saw written, as
            // at the note.)
            let journal = crate::watch::writes(memory, memory.saturating_add(read), true).map(|(_, pages)| pages.len());
            tracing::warn!(
                journal_pages_written = ?journal,
                last_file_or_dstorage_read_frame = landed,
                frames_since_a_read_landed_in_it = ?since_landing,
                frames_since_a_notice_in_it = ?since_notice,
                held_as_a_read_was_on_its_way = held[0],
                held_as_nothing_had_written_it = held[1],
                address = format_args!("{start:#x}"),
                bytes = read,
                shape = ?shape,
                now = reads,
                since_frame = was,
                frame,
                turns,
                uploads_from_zeros = uploads[0],
                uploads_filled = uploads[1],
                writes_between = between.as_str(),
                "a texture filled from zeros turned: what its uploads read now, and what wrote its memory since the last turn (MUD_VOLUME_WRITERS)"
            );
        }
        say();
        return;
    }
    // A texture not noted yet, its upload from zeros: noted if it is 3D.
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    if mode() < 2 && desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        say();
        return;
    }
    let shape = [desc.Width, u64::from(desc.Height), u64::from(desc.DepthOrArraySize), desc.Format.0 as u64, u64::from(desc.MipLevels)];
    // The other addresses the runtime shows its first 64 KiB page at (the
    // same physical pages mapped twice): a write through one of them is a
    // write of this texture's memory too, and is watched as well.
    const K64: usize = 64 << 10;
    let page = memory & !(K64 - 1);
    let others: Vec<u64> = crate::inplace::pages_of(page)
        .into_iter()
        .filter(|&p| p != page)
        .take(8)
        .map(|p| (p + (memory - page)) as u64)
        .collect();
    let (said, found, reached) = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.volumes.len() >= MOST || state.volumes.contains_key(&start) {
            return;
        }
        // (Only a texture said is looked for in the rings.)
        let said = may_say(0);
        let looked = said.then(|| (before(&state.rings, start, end), reach(&state.rings)));
        let volume = |end: u64, of: u64, uploads: [u64; 2]| Volume {
            end,
            of,
            copy,
            shape,
            noted: frame,
            uploads,
            zero: true,
            turns: 0,
            turned: frame,
            counts_then: [0; KINDS],
            counts: [0; KINDS],
            firsts: [None; KINDS],
            last: [0; KINDS],
            held: [0; 2],
        };
        state.volumes.insert(start, volume(end, 0, [1, 0]));
        for &other in &others {
            state.volumes.entry(other).or_insert_with(|| volume(other + read as u64, start, [0, 0]));
        }
        let (found, reached) = looked.unzip();
        (said, found, reached)
    };
    if said {
        let before = found.map_or_else(
            || "not looked at".to_owned(),
            |found| {
                let parts: Vec<String> = found
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.0 > 0)
                    .map(|(k, (count, first, last))| {
                        format!(
                            "{count} {} (first: {}; last: {})",
                            kind_name(k as u8),
                            first.map_or_else(String::new, |w| w.text(copy)),
                            last.map_or_else(String::new, |w| w.text(copy))
                        )
                    })
                    .collect();
                if parts.is_empty() { "none".to_owned() } else { parts.join("; ") }
            },
        );
        // The title's own processor: pages the journal saw written (none:
        // memory it does not watch).
        let journal = crate::watch::writes(memory, memory.saturating_add(read), true).map(|(_, pages)| pages.len());
        let gpu_only = crate::watch::gpu_only(memory, memory.saturating_add(read));
        let claimed = crate::home::claimed_at(memory);
        // (A texture the host renders to or writes through unordered access
        // over it: what shaders wrote is in that one's host copy.)
        let target = crate::resource::target_over(start, read as u64)
            .map(|(at, width, height, format)| format!("{width}x{height} format {format} at {at:#x}"));
        let soft_table = crate::soft::involved(memory, memory.saturating_add(read));
        let other_mappings: Vec<String> = others.iter().map(|a| format!("{a:#x}")).collect();
        tracing::warn!(
            address = format_args!("{start:#x}"),
            bytes = read,
            shape = ?shape,
            reads,
            frame,
            last_file_or_dstorage_read_frame = landed,
            journal_pages_written = ?journal,
            gpu_only,
            in_home_gpu_claim = claimed,
            host_written_texture_over_it = ?target,
            in_streamed_page_table = soft_table,
            other_mappings = ?other_mappings,
            writes_before = before.as_str(),
            rings_reach = reached.as_deref().unwrap_or(""),
            "a texture's upload read memory that reads as zeros: noted, with what wrote its memory before as far as the rings reach \
             (MUD_VOLUME_WRITERS)"
        );
    }
    say();
}

/// Says the first writes of each kind into noted textures not said yet, and
/// every ten seconds the sum.
fn say() {
    use std::fmt::Write as _;
    let lines: Vec<(u64, u64, [u64; 5], u64, String)> = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending.is_empty() {
            Vec::new()
        } else {
            let pending = std::mem::take(&mut state.pending);
            pending
                .iter()
                .filter_map(|&(start, kind)| {
                    let v = state.volumes.get(&start)?;
                    let w = v.firsts[usize::from(kind)]?;
                    Some((start, v.of, v.shape, v.noted, w.text(v.copy)))
                })
                .collect()
        }
    };
    for (start, of, shape, noted, write) in lines {
        if may_say(2) {
            // (`of`: written through another mapping of its pages.)
            let (texture, through) = if of == 0 { (start, None) } else { (of, Some(start)) };
            tracing::warn!(
                address = format_args!("{texture:#x}"),
                through_another_mapping_at = ?through.map(|a| format!("{a:#x}")),
                shape = ?shape,
                noted_in_frame = noted,
                write = write.as_str(),
                "the first write of its kind into a texture filled from zeros (MUD_VOLUME_WRITERS)"
            );
        }
    }
    static LINE: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = LINE.load(Relaxed);
    if now.saturating_sub(was) < 10_000 || LINE.compare_exchange(was, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // (The textures themselves; their other mappings apart.)
    let own = || state.volumes.values().filter(|v| v.of == 0);
    let noted = own().count();
    let mappings = state.volumes.len() - noted;
    let mappings_written = state.volumes.values().filter(|v| v.of != 0 && v.counts.iter().any(|&n| n > 0)).count();
    let zero_now = own().filter(|v| v.zero).count();
    let ever_filled = own().filter(|v| v.uploads[1] > 0).count();
    let unwritten = own().filter(|v| v.counts.iter().all(|&n| n == 0)).count();
    let mut by_kind = String::new();
    for k in 0..KINDS {
        let with = state.volumes.values().filter(|v| v.counts[k] > 0).count();
        if with > 0 {
            let writes: u64 = state.volumes.values().map(|v| v.counts[k]).sum();
            let _ = write!(by_kind, "{}{with} by {} ({writes} writes)", if by_kind.is_empty() { "" } else { ", " }, kind_name(k as u8));
        }
    }
    let mut most: Vec<(&u64, &Volume)> = state.volumes.iter().filter(|(_, v)| v.of == 0).collect();
    most.sort_unstable_by_key(|(_, v)| std::cmp::Reverse(v.uploads[0]));
    let most: Vec<String> = most
        .iter()
        .take(6)
        .map(|(at, v)| {
            format!(
                "{at:#x} {}x{}x{} format {}: {} uploads from zeros, {} filled, {} turns, writes {}",
                v.shape[0],
                v.shape[1],
                v.shape[2],
                v.shape[3],
                v.uploads[0],
                v.uploads[1],
                v.turns,
                since(&v.counts, &[0; KINDS])
            )
        })
        .collect();
    drop(state);
    tracing::info!(
        "textures filled from zeros (MUD_VOLUME_WRITERS): {noted} noted, {zero_now} read zeros at their last upload, {ever_filled} filled \
         at some upload since, {unwritten} with no write seen at their own address since noted; {mappings} other mappings of their pages \
         watched, {mappings_written} of them written; written since noted (textures and mappings): {}; the most uploaded from zeros: {}",
        if by_kind.is_empty() { "none" } else { by_kind.as_str() },
        most.join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(start: u64, len: u64, frame: u64) -> Write {
        Write { start, len, frame, what: "test", program: 0, host: 0 }
    }

    /// The writes the rings hold into a texture's memory are counted by kind,
    /// with the first and the last; writes beside it are not.
    #[test]
    fn writes_before_a_texture_is_noted_are_found_by_kind() {
        let mut rings: [VecDeque<Write>; KINDS] = [const { VecDeque::new() }; KINDS];
        rings[4].push_back(write(0x1000, 0x100, 1)); // ends where the texture starts
        rings[4].push_back(write(0x10f0, 0x20, 2)); // over its start
        rings[4].push_back(write(0x1800, 0x10, 3)); // inside
        rings[usize::from(LIST)].push_back(write(0x2000, 0x10, 4)); // past its end
        rings[usize::from(TABLE_UAV)].push_back(write(0x0, 0x10_000, 5)); // over all of it
        let found = before(&rings, 0x1100, 0x2000);
        assert_eq!(found[4].0, 2);
        assert_eq!(found[4].1.map(|w| w.frame), Some(2));
        assert_eq!(found[4].2.map(|w| w.frame), Some(3));
        assert_eq!(found[usize::from(LIST)].0, 0);
        assert_eq!(found[usize::from(TABLE_UAV)].0, 1);
        let mut counts = [0; KINDS];
        counts[4] = 3;
        counts[usize::from(ROOT_UAV)] = 1;
        let mut then = [0; KINDS];
        then[4] = 1;
        assert_eq!(since(&counts, &then), format!("2 {}, 1 {}", kind_name(4), kind_name(ROOT_UAV)));
        assert_eq!(since(&then, &then), "none");
        assert_eq!(command_name("CopyTextureRegion"), "CopyTextureRegion");
        assert_eq!(command_name("Other"), "a list command");
    }
}
