//! p09-a0 (merged with p04-a0 and p09-s1/s2/s4/s7) of the AMD speed plan: the W0 census. All of it
//! counts only with `CMAC_AMD_W0_COUNTERS` on an AMD card (vendor 0x1002, [`super::super::w0::on`]);
//! off (unset, or any other card) every entry here returns at its first load, takes no lock, keeps
//! no map and records nothing, so the recorded commands are as they were.
//!
//! - **Targets made** ([`made`], from `crate::resource`'s `host_texture`): each render or depth
//!   target's host copy, how it was made (placed by the title in a heap of the layer's, in the alias
//!   pool, in a heap of its own, committed), whether its format is typeless, how many formats it was
//!   made castable to, and whether a clear value went with it. Rows by kind, one window's makes a
//!   row ([`MADE_EVENT`], line `targets made`).
//! - **Clears** ([`clear`], from `crate::list`'s `clear_rtv` / `clear_dsv`): kind, the view's typed
//!   format beside the texture's (a typeless depth texture's typed view), the value, how the texture
//!   was made, rectangles or whole, and whether the value and format are the ones it was made with
//!   (the driver's fast-clear hint). Rows by all of those ([`CLEAR_EVENT`], line `clear census`).
//! - **The depth copy program's grid** ([`depth_copy_dispatched`], from `crate::draw`'s dispatch):
//!   for program ec982aaadc623a49, which writes the shadow depth maps through unordered access right
//!   after their twins are copied in, whether its grid (groups x numthreads x the 2x2 texels a
//!   thread writes, [`footprint`]) reaches every texel of its destination's top level. The program
//!   was read for p09-a4(ii) (`super::shadow_skip`): one block, no early out, four stores a thread,
//!   so a whole grid writes the whole level of the slice it names (p04-a3 still needs its own
//!   proof for the depth export) ([`COVER_EVENT`], line `depth copy grid`).
//! - **Phase words** ([`phase_all`], from `crate::list::thin`): the title's clears, copies, resolves
//!   and barriers say the title's render phase first while lists take timestamps, as draws and
//!   dispatches do, so they are charged to their phase and not to "outside" (p09-s1). Counted
//!   ([`PHASE_EVENT`], line `phase words`).
//!
//! The window ([`window`]) is the lane's 5 s report (`super::rt_post_window`). Counters and log
//! lines; the phase words are the one change to what is recorded, and only with the switch on.

use std::collections::HashMap;
use std::sync::Mutex;

use super::super::w0;

/// The black box's `amd.w0.clear_census` (789), one a clear row a window: `aux` the row (bits 0-7) |
/// a depth clear (1<<8) | rectangles (1<<9) | stencil cleared (1<<10); words: pack16(clears, view
/// format, texture format, made << 8 | match); the value (colour: r, g bits as two u32; depth: depth
/// bits, stencil); colour: b, a bits (depth: 0); pack16(width, height, 0, the window's frames).
pub(crate) const CLEAR_EVENT: u16 = 789;

/// The black box's `amd.w0.target_made` (790), one a made row a window: `aux` the row | depth
/// (1<<8); words: pack16(textures, host format, typeless, made); textures made castable, formats
/// they were made castable to in all; textures given a clear value, textures of 1920x1080 or more;
/// the window's frames.
pub(crate) const MADE_EVENT: u16 = 790;

/// The black box's `amd.w0.depth_copy_cover` (791), one a grid row a window: `aux` the row | covers
/// the top level (1<<8) | no destination known (1<<9); words: the program; pack16(texels x, y, z,
/// dispatches); pack16(destination width, height, format, levels); the window's frames.
pub(crate) const COVER_EVENT: u16 = 791;

/// The black box's `amd.w0.phase_words` (792), one a window with any: `aux` 0; words: title clears,
/// copies, resolves and barriers that said their phase first, 0, 0, the window's frames.
pub(crate) const PHASE_EVENT: u16 = 792;

/// Rows a table keeps (more are counted as left out).
pub(crate) const MOST_ROWS: usize = 48;

/// Targets remembered (for a clear's look-up): more are not remembered, counted.
pub(crate) const MOST_TARGETS: usize = 1 << 16;

/// The depth copy program (the shadow depth maps' writer after their twins are copied in).
pub(crate) const DEPTH_COPY: &str = "ec982aaadc623a49";

const RENDER_TARGET: u32 = 1;
const DEPTH_STENCIL: u32 = 2;

/// How a target's host copy was made (`crate::resource`'s `host_texture`).
#[allow(dead_code)] // (made by the resource.rs hook, exec/hooks/twin-frame.md)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Made {
    /// Not seen made (made before the census, or not a target).
    Unknown = 0,
    /// The title placed it in its memory: a piece of a heap of the layer's (`crate::texheap`), made
    /// with no clear value whatever the title gave.
    TitlePlaced = 1,
    /// Placed in the alias pool's heap (`crate::poolheap`).
    Pool = 2,
    /// Placed in a heap of its own (`crate::placedrt`).
    OwnHeap = 3,
    /// Committed.
    Committed = 4,
}

impl Made {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Made::Unknown => "not seen made",
            Made::TitlePlaced => "title-placed",
            Made::Pool => "alias pool",
            Made::OwnHeap => "own heap",
            Made::Committed => "committed",
        }
    }

    /// `crate::resource`'s answer for a title texture: pooled, committed, else in a heap of its own.
    #[allow(dead_code)] // (the resource.rs hook)
    pub(crate) const fn of(pooled: bool, committed: bool) -> Self {
        if pooled {
            Made::Pool
        } else if committed {
            Made::Committed
        } else {
            Made::OwnHeap
        }
    }
}

/// How a clear's value and format stand to the ones its texture was made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Match {
    /// The texture is not remembered (made before the census or past [`MOST_TARGETS`]).
    NotKnown = 0,
    /// Made with no clear value.
    NoValue = 1,
    /// Same format and value.
    Same = 2,
    /// Same format, another value.
    OtherValue = 3,
    /// Another format.
    OtherFormat = 4,
}

impl Match {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Match::NotKnown => "texture not known",
            Match::NoValue => "made with no clear value",
            Match::Same => "same as made",
            Match::OtherValue => "another value than made",
            Match::OtherFormat => "another format than made",
        }
    }
}

/// Whether a DXGI format is typeless.
pub(crate) const fn typeless(format: u32) -> bool {
    matches!(format, 1 | 5 | 9 | 15 | 19 | 21 | 23 | 27 | 33 | 39 | 44 | 48 | 53 | 60 | 70 | 73 | 76 | 79 | 82 | 87 | 90 | 94 | 97)
}

/// What a target was made with, remembered for its clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub made: Made,
    /// The clear value given (format, then colour or depth and stencil), if one.
    pub clear: Option<[u32; 5]>,
}

/// A clear as the title asks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Clear {
    pub depth: bool,
    /// Depth clears: the flags (1 depth, 2 stencil).
    pub flags: u32,
    pub view_format: u32,
    pub texture_format: u32,
    /// Colour: the four floats' bits; depth: the depth's bits, the stencil, 0, 0.
    pub value: [u32; 4],
    pub rects: bool,
}

/// How a clear stands to what its texture was made with. Pure.
pub(crate) fn matched(c: &Clear, t: Option<&Target>) -> Match {
    let Some(t) = t else { return Match::NotKnown };
    let Some(v) = t.clear else { return Match::NoValue };
    if v[0] != c.view_format {
        return Match::OtherFormat;
    }
    let same = if c.depth {
        (c.flags & 1 == 0 || v[1] == c.value[0]) && (c.flags & 2 == 0 || v[2] & 0xFF == c.value[1] & 0xFF)
    } else {
        v[1..5] == c.value
    };
    if same { Match::Same } else { Match::OtherValue }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct ClearKey {
    clear: Clear,
    made: Made,
    matched: Match,
}

#[derive(Clone, Copy, Debug, Default)]
struct ClearRow {
    n: u64,
    width: u64,
    height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct MadeKey {
    depth: bool,
    format: u32,
    made: Made,
}

#[derive(Clone, Copy, Debug, Default)]
struct MadeRow {
    n: u64,
    castable: u64,
    casts: u64,
    with_value: u64,
    big: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct CoverKey {
    threads: [u64; 3],
    dest: Option<(u64, u32, u32, u16)>,
}

#[derive(Default)]
struct Census {
    targets: HashMap<usize, Target>,
    targets_left: u64,
    made: HashMap<MadeKey, MadeRow>,
    clears: HashMap<ClearKey, ClearRow>,
    clears_left: u64,
    covers: HashMap<CoverKey, u64>,
    covers_left: u64,
}

static CENSUS: Mutex<Option<Census>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Census) -> R) -> R {
    let mut g = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Census::default))
}

#[allow(clippy::too_many_arguments)] // one call site per path, each with its own fields
fn note_made(c: &mut Census, key: usize, depth: bool, format: u32, width: u64, height: u32, clear: Option<[u32; 5]>, made: Made, casts: usize) {
    if c.targets.len() < MOST_TARGETS || c.targets.contains_key(&key) {
        c.targets.insert(key, Target { made, clear });
    } else {
        c.targets_left += 1;
    }
    let r = c.made.entry(MadeKey { depth, format, made }).or_default();
    r.n += 1;
    r.castable += u64::from(casts > 0);
    r.casts += casts as u64;
    r.with_value += u64::from(clear.is_some());
    r.big += u64::from(super::big(width, height));
}

/// `crate::resource`'s `host_texture`, a texture's host copy made (`texture` its pointer): its host
/// format, resource flags and size, the clear value given (format first), how it was made, the
/// formats it was made castable to. Only render and depth targets are noted. With
/// `CMAC_TWIN_READERS` on as well, a big 10-bit target is watched for its readers
/// (`crate::twinreaders::watch`, p04-a6's gate). Off: one load.
#[allow(clippy::too_many_arguments)] // the made texture's own facts
#[allow(dead_code)] // (called once the registry applies this lane's hook, exec/hooks/twin-frame.md)
pub(crate) fn made(texture: usize, format: u32, flags: u32, width: u64, height: u32, clear: Option<&[u32; 5]>, how: Made, casts: usize) {
    // (p09-s3, `CMAC_AMD_CLEAR_HINT`: whether this target was made with a learned clear value.)
    super::clear_hint::made(texture, flags);
    if !w0::on() || flags & (RENDER_TARGET | DEPTH_STENCIL) == 0 {
        return;
    }
    let depth = flags & DEPTH_STENCIL != 0;
    with(|c| note_made(c, texture, depth, format, width, height, clear.copied(), how, casts));
    // (Waste hunt item 7, 2026-12-29: a big R32G32B32A32_UINT target too, for the phase-81 clear.)
    if !depth && (super::ten_bit(format) || super::wide_uint(format)) && super::big(width, height) && crate::twinreaders::on() {
        crate::twinreaders::watch(texture, width, height, format);
    }
}

fn note_clear(c: &mut Census, key: usize, clear: Clear, width: u64, height: u32) {
    let t = c.targets.get(&key).copied();
    let k = ClearKey { clear, made: t.map_or(Made::Unknown, |t| t.made), matched: matched(&clear, t.as_ref()) };
    if c.clears.len() >= MOST_ROWS && !c.clears.contains_key(&k) {
        c.clears_left += 1;
        return;
    }
    let r = c.clears.entry(k).or_default();
    r.n += 1;
    r.width = width;
    r.height = height;
}

/// `crate::list`'s `clear_rtv` / `clear_dsv` (`clear.depth`), on host texture `texture` (its
/// pointer, `width` x `height`). Off: one load.
pub(crate) fn clear(texture: usize, clear: Clear, width: u64, height: u32) {
    if !w0::on() {
        return;
    }
    with(|c| note_clear(c, texture, clear, width, height));
}

/// [`clear`] of a colour target as `crate::list` has it: the host texture, its view's format (0:
/// the texture's), the colour, rectangles or not.
#[allow(dead_code)] // (called once the registry applies this lane's hook, exec/hooks/twin-frame.md)
pub(crate) fn clear_colour(texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, view_format: u32, colour: &[f32; 4], rects: bool) {
    let hint = super::clear_hint::on();
    if !w0::on() && !hint {
        return;
    }
    // SAFETY: a plain query of a live texture.
    let d = unsafe { texture.GetDesc() };
    let tf = d.Format.0 as u32;
    let value = colour.map(f32::to_bits);
    if hint {
        let v = [view_format, value[0], value[1], value[2], value[3]];
        super::clear_hint::cleared(texture, &d, super::clear_hint::Cleared { value: v, depth_flags: 0 }, rects);
    }
    if !w0::on() {
        return;
    }
    let c = Clear { depth: false, flags: 0, view_format: if view_format == 0 { tf } else { view_format }, texture_format: tf, value, rects };
    clear(windows::core::Interface::as_raw(texture) as usize, c, d.Width, d.Height);
}

/// [`clear`] of a depth target as `crate::list` has it: the host texture, its view's format (0: the
/// texture's), the flags (1 depth, 2 stencil), depth, stencil, rectangles or not.
#[allow(dead_code)] // (called once the registry applies this lane's hook, exec/hooks/twin-frame.md)
pub(crate) fn clear_depth(
    texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    view_format: u32,
    flags: u32,
    depth: f32,
    stencil: u8,
    rects: bool,
) {
    let hint = super::clear_hint::on();
    if !w0::on() && !hint {
        return;
    }
    // SAFETY: a plain query of a live texture.
    let d = unsafe { texture.GetDesc() };
    let tf = d.Format.0 as u32;
    if hint {
        let v = [view_format, depth.to_bits(), u32::from(stencil), 0, 0];
        super::clear_hint::cleared(texture, &d, super::clear_hint::Cleared { value: v, depth_flags: flags & 3 }, rects);
    }
    if !w0::on() {
        return;
    }
    let c = Clear {
        depth: true,
        flags: flags & 3,
        view_format: if view_format == 0 { tf } else { view_format },
        texture_format: tf,
        value: [depth.to_bits(), u32::from(stencil), 0, 0],
        rects,
    };
    clear(windows::core::Interface::as_raw(texture) as usize, c, d.Width, d.Height);
}

/// Whether a dispatch of program `hash` is the depth copy's (the hook then looks up its
/// destination). Off: one load.
#[inline]
#[allow(dead_code)] // (called once the registry applies this lane's hook, exec/hooks/twin-frame.md)
pub(crate) fn depth_copy(hash: &str) -> bool {
    w0::on() && hash.eq_ignore_ascii_case(DEPTH_COPY)
}

/// The grid in threads: groups times the program's thread-group size (none known: the groups).
pub(crate) fn grid(groups: [u32; 3], threads: Option<[u32; 3]>) -> [u64; 3] {
    let t = threads.unwrap_or([1, 1, 1]);
    std::array::from_fn(|d| u64::from(groups[d]) * u64::from(t[d].max(1)))
}

/// The depth copy's grid in threads (`grid`) as texels: x and y times the 2x2 a thread writes
/// (`super::shadow_skip::FOOTPRINT`). Pure.
pub(crate) fn footprint(threads: [u64; 3]) -> [u64; 3] {
    std::array::from_fn(|d| threads[d] * u64::from(super::shadow_skip::FOOTPRINT[d]))
}

/// Whether a grid reaches every texel of a top level of `width` x `height` (one slice). Pure.
pub(crate) const fn covers(grid: [u64; 3], width: u64, height: u32) -> bool {
    grid[0] >= width && grid[1] >= height as u64 && grid[2] >= 1
}

fn note_cover(c: &mut Census, key: CoverKey) {
    if c.covers.len() >= MOST_ROWS && !c.covers.contains_key(&key) {
        c.covers_left += 1;
        return;
    }
    *c.covers.entry(key).or_default() += 1;
}

/// `crate::draw`'s dispatch of the depth copy program ([`depth_copy`]): its groups, its thread-group
/// size, and its unordered destination's host texture (`dest` its pointer, 0 none known; from the
/// draw's own look-up, alive while the dispatch is recorded).
#[allow(dead_code)] // (called once the registry applies this lane's hook, exec/hooks/twin-frame.md)
pub(crate) fn depth_copy_dispatched(dest: usize, groups: [u32; 3], threads: Option<[u32; 3]>) {
    if !w0::on() {
        return;
    }
    let dest = (dest != 0)
        .then(|| {
            let raw = dest as *mut core::ffi::c_void;
            // SAFETY: `dest` is a live host texture's pointer (the dispatch's destination, held by
            // its title resource while the dispatch is recorded); borrowed, not released.
            let t = unsafe { <windows::Win32::Graphics::Direct3D12::ID3D12Resource as windows::core::Interface>::from_raw_borrowed(&raw) }?;
            // SAFETY: a plain query of a live texture.
            let d = unsafe { t.GetDesc() };
            Some((d.Width, d.Height, d.Format.0 as u32, d.MipLevels))
        })
        .flatten();
    // (p09-a4(ii)'s proof [read in code]: each thread writes 2x2 texels, so the grid in texels is the
    // threads times `shadow_skip::FOOTPRINT`; counted in threads alone it was called short by half.)
    let key = CoverKey { threads: footprint(grid(groups, threads)), dest };
    with(|c| note_cover(c, key));
}

static PHASE_ALL: w0::Counter = w0::Counter::new();

/// `crate::list::thin`'s clears, copies, resolves and barriers: whether to say the title's render
/// phase first (then `in_phase`, which says it only while lists take timestamps). Counted when it
/// is said. Off: one load, false, and the stream is as it was.
#[inline]
#[allow(dead_code)] // (called once the registry applies this lane's hook, exec/hooks/twin-frame.md)
pub(crate) fn phase_all() -> bool {
    let on = w0::on();
    if on && crate::cardzones::phased() {
        PHASE_ALL.add_if(on, 1);
    }
    on
}

fn colour_text(v: &[u32; 4]) -> String {
    let f = v.map(f32::from_bits);
    format!("({}, {}, {}, {})", f[0], f[1], f[2], f[3])
}

/// A clear row's text.
fn clear_text(k: &ClearKey, r: &ClearRow, frames: f64) -> String {
    let c = &k.clear;
    let value = if c.depth {
        let mut s = String::new();
        if c.flags & 1 != 0 {
            s.push_str(&format!("depth {}", f32::from_bits(c.value[0])));
        }
        if c.flags & 2 != 0 {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(&format!("stencil {}", c.value[1]));
        }
        s
    } else {
        format!("colour {}", colour_text(&c.value))
    };
    format!(
        "{} {}x{} view f{} texture f{}{} {value}{}, {}, {}: {:.2}",
        if c.depth { "depth" } else { "colour" },
        r.width,
        r.height,
        c.view_format,
        c.texture_format,
        if typeless(c.texture_format) { " (typeless)" } else { "" },
        if c.rects { " rectangles" } else { " whole" },
        k.made.name(),
        k.matched.name(),
        r.n as f64 / frames
    )
}

/// The clear census line over `frames`.
fn clear_line(rows: &[(ClearKey, ClearRow)], left: u64, frames: u64) -> String {
    let f = frames.max(1) as f64;
    let all: u64 = rows.iter().map(|r| r.1.n).sum::<u64>() + left;
    let by = |m: Match| rows.iter().filter(|r| r.0.matched == m).map(|r| r.1.n).sum::<u64>() as f64 / f;
    let mut s = format!(
        "clear census (p09-a0, CMAC_AMD_W0_COUNTERS) over {frames} frames, a frame: {:.2} clears; same as made {:.2}, \
         another value {:.2}, another format {:.2}, made with no clear value {:.2}, texture not known {:.2}; rows \
         most first:",
        all as f64 / f,
        by(Match::Same),
        by(Match::OtherValue),
        by(Match::OtherFormat),
        by(Match::NoValue),
        by(Match::NotKnown)
    );
    for (k, r) in rows {
        s.push(' ');
        s.push_str(&clear_text(k, r, f));
        s.push(';');
    }
    if left > 0 {
        s.push_str(&format!(" {left} more in rows not kept"));
    }
    s
}

fn clear_words(k: &ClearKey, r: &ClearRow, frames: u64) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    let c = &k.clear;
    [
        pack16([r.n, u64::from(c.view_format), u64::from(c.texture_format), (k.made as u64) << 8 | k.matched as u64]),
        pack32(u64::from(c.value[0]), u64::from(c.value[1])),
        if c.depth { 0 } else { pack32(u64::from(c.value[2]), u64::from(c.value[3])) },
        pack16([r.width, u64::from(r.height), 0, frames]),
    ]
}

fn clear_aux(row: usize, c: &Clear) -> u16 {
    (row.min(0xFF) as u16) | u16::from(c.depth) << 8 | u16::from(c.rects) << 9 | u16::from(c.depth && c.flags & 2 != 0) << 10
}

/// The targets made line over `frames`.
fn made_line(rows: &[(MadeKey, MadeRow)], left: u64, frames: u64) -> String {
    let mut s = format!("targets made (p09-a0, CMAC_AMD_W0_COUNTERS) over {frames} frames, by kind:");
    for (k, r) in rows {
        s.push_str(&format!(
            " {} f{}{} {}: {} made ({} castable, {} formats; {} with a clear value; {} of 1920x1080 or more);",
            if k.depth { "depth" } else { "colour" },
            k.format,
            if typeless(k.format) { " typeless" } else { " typed" },
            k.made.name(),
            r.n,
            r.castable,
            r.casts,
            r.with_value,
            r.big
        ));
    }
    if left > 0 {
        s.push_str(&format!(" {left} targets past the {MOST_TARGETS} remembered (their clears are 'texture not known')"));
    }
    s
}

fn made_words(k: &MadeKey, r: &MadeRow, frames: u64) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    [
        pack16([r.n, u64::from(k.format), u64::from(typeless(k.format)), k.made as u64]),
        pack32(r.castable, r.casts),
        pack32(r.with_value, r.big),
        frames,
    ]
}

/// The depth copy grid line over `frames`.
fn cover_line(rows: &[(CoverKey, u64)], left: u64, frames: u64) -> String {
    let f = frames.max(1) as f64;
    let mut s = format!(
        "depth copy grid (p09-a0, CMAC_AMD_W0_COUNTERS) program {DEPTH_COPY} over {frames} frames, a frame (the grid \
         in texels, 2x2 a thread; the program has no early out):"
    );
    for (k, n) in rows {
        let [x, y, z] = k.threads;
        match k.dest {
            Some((w, h, fmt, mips)) => s.push_str(&format!(
                " {x}x{y}x{z} texels to {w}x{h} f{fmt} ({mips} levels): {}, {:.2};",
                if covers(k.threads, w, h) { "covers the top level" } else { "does not cover the top level" },
                *n as f64 / f
            )),
            None => s.push_str(&format!(" {x}x{y}x{z} texels, no destination known: {:.2};", *n as f64 / f)),
        }
    }
    if left > 0 {
        s.push_str(&format!(" {left} more in rows not kept"));
    }
    s
}

fn cover_words(k: &CoverKey, n: u64, frames: u64) -> [u64; 4] {
    use crate::cutdiag::pack16;
    let (w, h, fmt, mips) = k.dest.unwrap_or_default();
    let program = u64::from_str_radix(DEPTH_COPY, 16).unwrap_or(0);
    [program, pack16([k.threads[0], k.threads[1], k.threads[2], n]), pack16([w, u64::from(h), u64::from(fmt), u64::from(mips)]), frames]
}

fn cover_aux(row: usize, k: &CoverKey) -> u16 {
    let covered = k.dest.is_some_and(|(w, h, ..)| covers(k.threads, w, h));
    (row.min(0xFF) as u16) | u16::from(covered) << 8 | u16::from(k.dest.is_none()) << 9
}

fn phase_line(n: u64, frames: u64) -> String {
    format!(
        "phase words (p09-a0, CMAC_AMD_W0_COUNTERS) over {frames} frames: {:.2} title clears, copies, resolves and \
         barriers a frame said their render phase first (charged to it, not to outside)",
        n as f64 / frames.max(1) as f64
    )
}

fn sorted<K: Ord + Copy, V: Copy>(m: &mut HashMap<K, V>, n: impl Fn(&V) -> u64) -> Vec<(K, V)> {
    let mut v: Vec<(K, V)> = m.drain().collect();
    v.sort_by(|a, b| n(&b.1).cmp(&n(&a.1)).then(a.0.cmp(&b.0)));
    v
}

/// The lane's window (`super::rt_post_window`, about 5 s, `frames` presented): each table's line and
/// events, the tables emptied (the targets remembered stay). Off: returns at once.
pub(crate) fn window(frames: u64) {
    if !w0::on() || frames == 0 {
        return;
    }
    let (clears, clears_left, made, made_left, covers, covers_left) = with(|c| {
        let left = std::mem::take(&mut c.targets_left);
        (
            sorted(&mut c.clears, |r| r.n),
            std::mem::take(&mut c.clears_left),
            sorted(&mut c.made, |r| r.n),
            left,
            sorted(&mut c.covers, |n| *n),
            std::mem::take(&mut c.covers_left),
        )
    });
    let phases = PHASE_ALL.take();
    let bb = mudskipper_blackbox::running();
    if !clears.is_empty() {
        crate::overlay::record::logged("CLEARS", clear_line(&clears, clears_left, frames));
        if bb {
            for (i, (k, r)) in clears.iter().enumerate() {
                super::super::event(CLEAR_EVENT, clear_aux(i, &k.clear), clear_words(k, r, frames));
            }
        }
    }
    if !made.is_empty() {
        crate::overlay::record::logged("TARGETS", made_line(&made, made_left, frames));
        if bb {
            for (i, (k, r)) in made.iter().enumerate() {
                super::super::event(MADE_EVENT, (i.min(0xFF) as u16) | u16::from(k.depth) << 8, made_words(k, r, frames));
            }
        }
    }
    if !covers.is_empty() {
        crate::overlay::record::logged("DEPTHCOPY", cover_line(&covers, covers_left, frames));
        if bb {
            for (i, (k, n)) in covers.iter().enumerate() {
                super::super::event(COVER_EVENT, cover_aux(i, k), cover_words(k, *n, frames));
            }
        }
    }
    if phases > 0 {
        crate::overlay::record::logged("PHASEWORD", phase_line(phases, frames));
        if bb {
            super::super::event(PHASE_EVENT, 0, [phases, 0, 0, frames]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_or_another_card_nothing_is_counted_or_kept() {
        // (CMAC_AMD_W0_COUNTERS is never set in the tests: off on either card.)
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                made(0x1000, 39, DEPTH_STENCIL, 3840, 2160, Some(&[40, 0x3F80_0000, 0, 0, 0]), Made::Committed, 1);
                let c = Clear { depth: true, flags: 1, view_format: 40, texture_format: 39, value: [0, 0, 0, 0], rects: false };
                clear(0x1000, c, 3840, 2160);
                assert!(!depth_copy(DEPTH_COPY));
                depth_copy_dispatched(0, [8, 8, 1], Some([8, 8, 1]));
                assert!(!phase_all());
                window(100);
            });
        }
        assert_eq!(PHASE_ALL.get(), 0);
        let g = CENSUS.lock().unwrap();
        assert!(g.as_ref().is_none_or(|c| c.targets.is_empty() && c.clears.is_empty() && c.covers.is_empty() && c.made.is_empty()));
    }

    #[test]
    fn a_clear_matches_what_its_texture_was_made_with() {
        let one = 1.0f32.to_bits();
        let d = Clear { depth: true, flags: 1, view_format: 40, texture_format: 39, value: [one, 0, 0, 0], rects: false };
        assert_eq!(matched(&d, None), Match::NotKnown);
        let t = |clear| Target { made: Made::Committed, clear };
        assert_eq!(matched(&d, Some(&t(None))), Match::NoValue);
        assert_eq!(matched(&d, Some(&t(Some([40, one, 7, 0, 0])))), Match::Same);
        // (Stencil not cleared: its value does not count.)
        assert_eq!(matched(&d, Some(&t(Some([40, one, 9, 0, 0])))), Match::Same);
        let ds = Clear { flags: 3, value: [one, 9, 0, 0], ..d };
        assert_eq!(matched(&ds, Some(&t(Some([40, one, 7, 0, 0])))), Match::OtherValue);
        assert_eq!(matched(&d, Some(&t(Some([40, 0, 0, 0, 0])))), Match::OtherValue);
        assert_eq!(matched(&d, Some(&t(Some([41, one, 0, 0, 0])))), Match::OtherFormat);
        let zero = [0u32; 4];
        let c = Clear { depth: false, flags: 0, view_format: 24, texture_format: 23, value: zero, rects: false };
        assert_eq!(matched(&c, Some(&t(Some([24, 0, 0, 0, 0])))), Match::Same);
        assert_eq!(matched(&c, Some(&t(Some([24, 0, 0, 0, one])))), Match::OtherValue);
    }

    #[test]
    fn the_census_tables_and_lines() {
        let mut c = Census::default();
        note_made(&mut c, 1, true, 39, 3840, 2160, Some([40, 0, 0, 0, 0]), Made::Committed, 1);
        note_made(&mut c, 2, false, 24, 2048, 2048, None, Made::TitlePlaced, 0);
        let d = Clear { depth: true, flags: 1, view_format: 40, texture_format: 39, value: [0, 0, 0, 0], rects: false };
        for _ in 0..4 {
            note_clear(&mut c, 1, d, 3840, 2160);
        }
        let k = Clear { depth: false, flags: 0, view_format: 24, texture_format: 24, value: [0; 4], rects: true };
        note_clear(&mut c, 2, k, 2048, 2048);
        note_clear(&mut c, 3, k, 2048, 2048);
        let clears = sorted(&mut c.clears, |r| r.n);
        assert_eq!(clears.len(), 3);
        assert_eq!(clears[0].1.n, 4);
        assert_eq!(clears[0].0.matched, Match::Same);
        let l = clear_line(&clears, 0, 2);
        assert!(l.starts_with("clear census (p09-a0, CMAC_AMD_W0_COUNTERS) over 2 frames, a frame: 3.00 clears; same as made 2.00"), "{l}");
        assert!(l.contains("depth 3840x2160 view f40 texture f39 (typeless) depth 0 whole, committed, same as made: 2.00;"), "{l}");
        assert!(l.contains("title-placed, made with no clear value: 0.50;"), "{l}");
        assert!(l.contains("not seen made, texture not known: 0.50;"), "{l}");
        let w = clear_words(&clears[0].0, &clears[0].1, 2);
        assert_eq!(w[0], crate::cutdiag::pack16([4, 40, 39, (Made::Committed as u64) << 8 | Match::Same as u64]));
        assert_eq!(clear_aux(0, &clears[0].0.clear), 1 << 8);
        let made = sorted(&mut c.made, |r| r.n);
        let l = made_line(&made, 0, 2);
        assert!(l.contains("depth f39 typeless committed: 1 made (1 castable, 1 formats; 1 with a clear value; 1 of 1920x1080 or more);"), "{l}");
        assert!(l.contains("colour f24 typed title-placed: 1 made (0 castable, 0 formats; 0 with a clear value;"), "{l}");
        for code in [CLEAR_EVENT, MADE_EVENT, COVER_EVENT, PHASE_EVENT] {
            assert!(crate::amd_speed::plan_code(code), "{code}");
        }
    }

    #[test]
    fn the_depth_copy_grid() {
        assert_eq!(grid([256, 256, 1], Some([8, 8, 1])), [2048, 2048, 1]);
        assert_eq!(grid([4, 4, 1], None), [4, 4, 1]);
        // (16x16 threads a group, 2x2 texels a thread: 64 groups reach 2048.)
        assert_eq!(footprint(grid([64, 64, 1], Some([16, 16, 1]))), [2048, 2048, 1]);
        assert!(covers(footprint(grid([64, 64, 1], Some([16, 16, 1]))), 2048, 2048));
        assert!(!covers(grid([64, 64, 1], Some([16, 16, 1])), 2048, 2048), "in threads alone it looked short");
        assert!(covers([2048, 2048, 1], 2048, 2048));
        assert!(covers([2056, 2048, 1], 2050, 2048));
        assert!(!covers([2048, 2040, 1], 2048, 2048));
        assert!(!covers([2048, 2048, 0], 2048, 2048));
        let k = CoverKey { threads: [2048, 2048, 1], dest: Some((2048, 2048, 39, 1)) };
        let l = cover_line(&[(k, 6)], 0, 2);
        assert!(l.contains("2048x2048x1 texels to 2048x2048 f39 (1 levels): covers the top level, 3.00;"), "{l}");
        assert_eq!(cover_aux(1, &k), 1 | 1 << 8);
        let none = CoverKey { threads: [8, 8, 1], dest: None };
        assert_eq!(cover_aux(0, &none), 1 << 9);
        assert_eq!(cover_words(&k, 6, 2)[0], 0xec98_2aaa_dc62_3a49);
        assert!(!typeless(40));
        assert!(typeless(39) && typeless(23) && typeless(44));
    }
}
