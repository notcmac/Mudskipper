//! Presented frames written to PNG files, to see what reaches the screen:
//! with `MUD_CAPTURE=<folder>`, every frame whose number is a power of
//! two (the frames the log reports) is saved as `frame-<n>.png`, at half
//! size. Only in builds with diagnostics.

use std::path::PathBuf;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The folder frames go to, if capturing.
pub(crate) fn folder() -> Option<&'static PathBuf> {
    static FOLDER: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = std::env::var_os("MUD_CAPTURE").map(PathBuf::from)?;
            // (Made where it is missing: the dumps of 2026-12-10 14:43 all
            // failed to save for want of it.)
            if let Err(error) = std::fs::create_dir_all(&folder) {
                tracing::warn!(%error, path = %folder.display(), "the capture folder could not be made");
            }
            Some(folder)
        })
        .as_ref()
}

/// Frames listed in `MUD_CAPTURE_FRAMES` (comma-separated): saved
/// too, and their draws traced at debug level.
pub(crate) fn listed(n: u64) -> bool {
    static LIST: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    let named = LIST
        .get_or_init(|| {
            let list = std::env::var("MUD_CAPTURE_FRAMES").unwrap_or_default();
            list.split(',')
                .filter_map(|f| f.trim().parse().ok())
                .collect()
        })
        .contains(&n);
    // `MUD_CAPTURE_WORLD`: also the 2nd and the 6th frame after the first
    // one that ran 500 draws or more (a title's first 3D frames: their
    // numbers depend on how long the menus were shown), and the 30th and
    // the 80th (the title opens with a cutscene made in the
    // engine: later shots of it, in case the first is dark by design).
    //
    // `MUD_CAPTURE_WORLD_ALSO` (comma-separated): more frames counted
    // from that first one (the title's blue patches show from
    // about the 118th frame on, when the window's model has arrived and
    // the reflections hold values: none of the four above has them).
    static ALSO: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    let also = ALSO.get_or_init(|| {
        let list = std::env::var("MUD_CAPTURE_WORLD_ALSO").unwrap_or_default();
        list.split(',')
            .filter_map(|f| f.trim().parse().ok())
            .collect()
    });
    let first = WORLD.load(std::sync::atomic::Ordering::Relaxed);
    let after = n.wrapping_sub(first);
    named || world_on() && first != u64::MAX && ([2, 6, 30, 80].contains(&after) || also.contains(&after)) || dump_window(n)
}

/// `MUD_DUMP_AT=<seconds>[,<frames>]` (diagnostics builds, 2026-12-10): the
/// `<frames>` (6 unless given) consecutive frames that begin once
/// `<seconds>` have passed since the first frame of the world (the first
/// of 500 draws or more, as `MUD_CAPTURE_WORLD` finds it, without that's
/// other captures) are [`listed`]: their targets
/// dumped with `MUD_DUMP_TARGETS`. Frame numbers after the world's start
/// were not what `MUD_CAPTURE_WORLD_ALSO` needed in practice (two reruns
/// dumped none of 600-605); this one asks for time, and says which frames
/// it took.
fn dump_at() -> Option<(f64, u64)> {
    static AT: std::sync::OnceLock<Option<(f64, u64)>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| parse_dump_at(&std::env::var("MUD_DUMP_AT").ok()?))
}

/// [`dump_at`]'s value: seconds, then frames (6 unless given, at least 1).
fn parse_dump_at(text: &str) -> Option<(f64, u64)> {
    let mut parts = text.split(',').map(str::trim);
    let seconds = parts.next()?.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0)?;
    let frames = parts.next().and_then(|f| f.parse::<u64>().ok()).unwrap_or(6).max(1);
    Some((seconds, frames))
}

/// When the world's first frame was presented ([`frame_drew`]).
static WORLD_AT: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// The first frame [`dump_at`] dumps, once chosen (`u64::MAX` before).
static DUMP_FROM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// Whether frame `n` is one of [`dump_at`]'s: the window begins at the
/// frame after the one asked about once its seconds have passed.
fn dump_window(n: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let Some((seconds, frames)) = dump_at() else { return false };
    let mut from = DUMP_FROM.load(Relaxed);
    if from == u64::MAX {
        let Some(at) = WORLD_AT.get() else { return false };
        if at.elapsed().as_secs_f64() < seconds {
            return false;
        }
        from = match DUMP_FROM.compare_exchange(u64::MAX, n + 1, Relaxed, Relaxed) {
            Ok(_) => {
                tracing::info!(first = n + 1, frames, "target dumps: these consecutive frames are dumped (MUD_DUMP_AT)");
                n + 1
            }
            Err(was) => was,
        };
    }
    in_window(n, from, frames)
}

/// Whether `n` is one of the `frames` frames from `from` on. Pure.
fn in_window(n: u64, from: u64, frames: u64) -> bool {
    from != u64::MAX && n >= from && n - from < frames
}

/// With a capture folder, for the frames [`listed`]: `what` is added to
/// the frame's `frame-<n>-ops.txt`, one line per draw, dispatch, copy or
/// drop in the order recorded (the title records on several threads, so
/// lines of different lists interleave; each names its list). The file
/// says which pass writes which target, to find the pass whose output
/// stays empty.
#[cfg(feature = "diagnostics")]
pub(crate) fn op(list: usize, what: impl FnOnce() -> String) {
    use std::io::Write;
    let frame = crate::queue::presented() + 1;
    if !listed(frame) {
        // Before the world: the last lines are kept, and written out when
        // it starts (`before-world-ops.txt`): what the title drew just
        // before (the title shows a title card there, whose text
        // did not show).
        if world_on() && WORLD.load(std::sync::atomic::Ordering::Relaxed) == u64::MAX {
            // At most 300 lines of a frame: the world's first frame alone
            // (thousands of operations, recorded before it is known to be
            // the world's) pushed everything before it out.
            static IN_FRAME: std::sync::Mutex<(u64, u32)> = std::sync::Mutex::new((0, 0));
            {
                let mut in_frame = IN_FRAME.lock().unwrap_or_else(|e| e.into_inner());
                if in_frame.0 != frame {
                    *in_frame = (frame, 0);
                }
                in_frame.1 += 1;
                if in_frame.1 > 300 {
                    return;
                }
            }
            let what = what();
            let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
            if ring.len() >= RING_LINES {
                ring.pop_front();
            }
            ring.push_back(format!("frame {frame} list {list:#x} {what}"));
        }
        return;
    }
    let Some(folder) = folder() else {
        return;
    };
    static FILE: std::sync::Mutex<Option<(u64, u64, std::fs::File)>> = std::sync::Mutex::new(None);
    let what = what();
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if file.as_ref().is_none_or(|f| f.0 != frame) {
        let Ok(made) = std::fs::File::create(folder.join(format!("frame-{frame}-ops.txt"))) else {
            return;
        };
        *file = Some((frame, 0, made));
    }
    if let Some((_, n, f)) = file.as_mut() {
        *n += 1;
        let _ = writeln!(f, "{n} list {list:#x} {what}");
    }
}

/// The last lines of [`op`] before the world.
#[cfg(feature = "diagnostics")]
static RING: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
#[cfg(feature = "diagnostics")]
const RING_LINES: usize = 6000;

/// Whether `MUD_CAPTURE_WORLD` is set.
fn world_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CAPTURE_WORLD").is_some())
}

/// The first frame that ran 500 draws or more (`MUD_CAPTURE_WORLD`).
static WORLD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// At the present of `frame`: the draws run on the host so far.
pub(crate) fn frame_drew(frame: u64, drawn: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    // (`MUD_SLOT_WATCH`: what the watched heap indices hold.)
    crate::slotwatch::slot_watch();
    // (`MUD_SLOT_FIND`: its scan thread started once.)
    crate::slotwatch::slot_find();
    // (`MUD_INDEX_PROBE`: who made views from the watched heap indices.)
    crate::indexprobe::read();
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let before = LAST.swap(drawn, Relaxed);
    if (world_on() || dump_at().is_some())
        && drawn.saturating_sub(before) >= 500
        && WORLD.compare_exchange(u64::MAX, frame, Relaxed, Relaxed).is_ok()
    {
        tracing::info!(frame, "the first frame of 500 draws or more: frames {} and {} are captured", frame + 2, frame + 6);
        let _ = WORLD_AT.set(std::time::Instant::now());
        #[cfg(feature = "diagnostics")]
        if let Some(folder) = folder() {
            let lines: Vec<String> = std::mem::take(&mut *RING.lock().unwrap_or_else(|e| e.into_inner())).into();
            let _ = std::fs::write(folder.join("before-world-ops.txt"), lines.join("
"));
        }
    }
}

/// Whether frame `n` is saved.
pub(crate) fn wanted(n: u64) -> bool {
    // Before the world, with `MUD_CAPTURE_WORLD`: every 16th frame too
    // (small pictures of menus, loading screens and title cards).
    let before_world = world_on() && n.is_multiple_of(16) && WORLD.load(std::sync::atomic::Ordering::Relaxed) == u64::MAX;
    // In the world: every 8th frame's picture, a timeline of the opening
    // cutscene (its shots do not fall on the same frame numbers from run to
    // run, so single frames cannot be compared between runs).
    let first = WORLD.load(std::sync::atomic::Ordering::Relaxed);
    let in_world = world_on() && first != u64::MAX && n > first && (n - first).is_multiple_of(8);
    folder().is_some() && (n.is_power_of_two() || listed(n) || before_world || in_world)
}

/// Saves 8-bit RGBA or BGRA rows (`pitch` bytes apart) as frame `n`.
pub(crate) fn save(n: u64, width: u32, height: u32, pitch: usize, bgra: bool, rows: &[u8]) {
    save_as(&format!("frame-{n}"), width, height, pitch, bgra, rows);
}

/// Saves 8-bit RGBA or BGRA rows as `<name>.png`, at half size.
fn save_as(name: &str, width: u32, height: u32, pitch: usize, bgra: bool, rows: &[u8]) {
    let Some(folder) = folder() else { return };
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    // Filter byte 0 per row, then RGB of every other pixel of every other row.
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        let row = &rows[(2 * y).min(height as usize - 1) * pitch..];
        for x in 0..w as usize {
            let p = &row[(2 * x).min(width as usize - 1) * 4..][..3];
            if bgra {
                raw.extend([p[2], p[1], p[0]]);
            } else {
                raw.extend_from_slice(p);
            }
        }
    }
    let png = encode(w, h, &raw);
    let path = folder.join(format!("{name}.png"));
    match std::fs::write(&path, png) {
        Ok(()) => tracing::info!(path = %path.display(), "frame saved"),
        Err(e) => tracing::warn!(error = %e, path = %path.display(), "frame not saved"),
    }
}

pub(crate) use crate::png::png;
use crate::png::encode;

/// Records a copy of `texture` (in the copy-source state) into a
/// readback buffer.
pub(crate) fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    read_back_of(device, list, texture, 0)
}

/// As [`read_back`], of subresource `sub` (the stencil plane of a
/// one-level, one-slice depth-stencil texture is subresource 1).
fn read_back_of(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    sub: u32,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: a live texture; outputs for one subresource.
    unsafe {
        let desc = texture.GetDesc();
        device.GetCopyableFootprints(
            &desc,
            sub,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total),
        );
    }
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; an open list; locations naming live resources.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: sub,
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint))
    }
}

/// Saves a frame read back by [`read_back`] (8-bit color only).
pub(crate) fn save_read_back(
    frame: u64,
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    let f = footprint.Footprint;
    let bgra = match f.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => false,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => true,
        other => {
            tracing::warn!(format = other.0, "frame not saved: not 8-bit color");
            return;
        }
    };
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished (every submission is waited for); the
    // mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let len = f.RowPitch as usize * f.Height as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), len);
        // (`MUD_PIXEL_TRACE`: the output's size, and the presented pixel.)
        OUTPUT_SIZE[0].store(f.Width, std::sync::atomic::Ordering::Relaxed);
        OUTPUT_SIZE[1].store(f.Height, std::sync::atomic::Ordering::Relaxed);
        let rgba_at = |x: u32, y: u32| {
            let at = y as usize * f.RowPitch as usize + x as usize * 4;
            rows.get(at..at + 4).map(|p| if bgra { [p[2], p[1], p[0], p[3]] } else { [p[0], p[1], p[2], p[3]] })
        };
        // (`auto` with no scene colour this frame: picked from the
        // presented frame, for the frames after; its luma as shown, 0..1.)
        if pick_due(frame) {
            let picks = pick_pixels(f.Width, f.Height, (f.Width, f.Height), |x, y| {
                rgba_at(x, y).map_or(0.0, |p| luma_of([p[0], p[1], p[2]].map(|c| f32::from(c) / 255.0)))
            });
            keep_picks(frame, "the presented frame", picks);
        }
        for (x, y, what) in trace_pixels(frame) {
            if let Some(rgba) = rgba_at(x, y).filter(|_| x < f.Width && y < f.Height) {
                tracing::info!(frame, pixel = format_args!("{x},{y}"), what, ?rgba, "pixel trace: the presented frame's pixel (MUD_PIXEL_TRACE)");
            }
        }
        save(frame, f.Width, f.Height, f.RowPitch as usize, bgra, rows);
        buffer.Unmap(0, None);
    }
}

/// With `MUD_DUMP_TARGETS` set: title textures the frames listed in
/// `MUD_CAPTURE_FRAMES` render to or write, in first-use order, saved
/// at that frame's present as `frame-<n>-<i>-<resource>-<w>x<h>-f<format>.png`
/// (what each holds at the end of the frame; formats normalized to show
/// structure: floats scaled by their largest value, depth by its range).
/// The host copies are held: the title may release a target before the
/// frame is presented.
static TARGETS: std::sync::Mutex<Vec<(usize, std::sync::Arc<crate::resource::HostTexture>)>> =
    std::sync::Mutex::new(Vec::new());

/// The programs that wrote each noted target in the frame (by resource),
/// as `crate::host::costs::name_of` names them (a replaced one with its
/// `[host RT …]` tag): logged with each dump ([`dump_one`]), 2026-12-10.
static WRITERS: std::sync::Mutex<Vec<(usize, Vec<std::sync::Arc<str>>)>> = std::sync::Mutex::new(Vec::new());

/// The programs that read each texture through a shader view in the frames
/// dumped, by resource, with its title memory (address, bytes; 0 where not
/// known): logged with each dump, the readers of the target itself and those
/// that read its memory through another texture (2026-12-11: the GI's
/// results are computed, the shade stays black; who reads them, and which
/// copy).
static READERS: std::sync::Mutex<Vec<(usize, (u64, u64), Vec<std::sync::Arc<str>>)>> = std::sync::Mutex::new(Vec::new());

/// Notes that the program this thread binds ([`writer_is`]) reads title
/// texture `resource` through a shader view in the frame being built.
pub(crate) fn note_reader(resource: crate::object::This) {
    if resource.is_null() || !dump_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let Some(reader) = WRITER.with(|w| w.borrow().clone()) else { return };
    let mut r = READERS.lock().unwrap_or_else(|e| e.into_inner());
    let at = match r.iter().position(|(t, _, _)| *t == resource as usize) {
        Some(at) => at,
        None => {
            if r.len() >= 8192 {
                return;
            }
            let span = crate::texture::title_span(resource, 0).unwrap_or((0, 0));
            r.push((resource as usize, span, Vec::new()));
            r.len() - 1
        }
    };
    if !r[at].2.iter().any(|n| n == &reader) {
        r[at].2.push(reader);
    }
}

/// `MUD_ENTRY_WATCH=<program>@<token>[,<token>...][|...]` (diagnostics, off
/// by default, 2026-12-11; `;` parts programs too where the Extra box lets
/// it through). `<program>` is a part of the program's name (case not
/// minded), or `<container part>:<name part>` where the container's bytes
/// must hold the first (`sr_tracing:CS_RayMiss`). A token is
/// `[u<user data>.]<entry>[/<dword>/<dword>...]`, hex numbers: the table
/// entry at byte `<entry>` (of the table at that user data dword, else of
/// any of the program's tables), which slot and view it shows (address,
/// format, dimension, size, a 1x1 default or not), and with dwords the 32-bit
/// words at those byte offsets of the memory it views (a constant buffer's,
/// a buffer view's) as floats and as hex. Logged when it changes and all of
/// them once a second. With host ray tracing on and off: whether the raster
/// path gets real environment cubes where the ray-traced one gets the zero
/// defaults, and the constants that pick between them.
fn entry_watch() -> &'static [(String, Option<String>, Vec<EntryToken>)] {
    static WATCH: std::sync::OnceLock<Vec<(String, Option<String>, Vec<EntryToken>)>> = std::sync::OnceLock::new();
    WATCH.get_or_init(|| parse_entry_watch(&std::env::var("MUD_ENTRY_WATCH").unwrap_or_default()))
}

/// A watched entry ([`entry_watch`]): the user data dword of its table (any
/// with none), its byte offset, the byte offsets of the dwords read from
/// what it views.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EntryToken {
    user_data: Option<u8>,
    entry: u32,
    dwords: Vec<u32>,
}

/// [`entry_watch`]'s text: per program, its name part, container part and
/// tokens. Pure.
fn parse_entry_watch(text: &str) -> Vec<(String, Option<String>, Vec<EntryToken>)> {
    let hex = |t: &str| u32::from_str_radix(t.trim().trim_start_matches("0x").trim_start_matches('+'), 16).ok();
    text.split([';', '|'])
        .filter_map(|w| {
            let (program, tokens) = w.split_once('@')?;
            let (container, name) = match program.split_once(':') {
                Some((c, n)) => (Some(c.trim().to_ascii_lowercase()), n.trim().to_ascii_lowercase()),
                None => (None, program.trim().to_ascii_lowercase()),
            };
            let tokens: Vec<EntryToken> = tokens
                .split(',')
                .filter_map(|t| {
                    let t = t.trim();
                    let (user_data, rest) = match t.strip_prefix('u').and_then(|r| r.split_once('.')) {
                        Some((ud, rest)) => (Some(ud.parse::<u8>().ok()?), rest),
                        None => (None, t),
                    };
                    let mut parts = rest.split('/');
                    let entry = hex(parts.next()?)?;
                    let dwords: Vec<u32> = parts.filter_map(hex).collect();
                    Some(EntryToken { user_data, entry, dwords })
                })
                .collect();
            (!name.is_empty() && !tokens.is_empty()).then_some((name, container, tokens))
        })
        .collect()
}

/// A watched program ([`entry_program`]): its name with its hash, and its
/// tokens.
type Watched = (std::sync::Arc<str>, &'static [EntryToken]);

std::thread_local! {
    /// The watched program whose tables this thread goes through now
    /// ([`entry_program`]).
    static ENTRY_PROGRAM: std::cell::RefCell<Option<Watched>> = const { std::cell::RefCell::new(None) };
}

/// The tables gone through next on this thread are program `hash`'s, named
/// by `name`, of `container` ([`entry_watch`]; each hash is looked up once).
pub(crate) fn entry_program(hash: &str, name: impl FnOnce() -> String, container: &[u8]) {
    let watch = entry_watch();
    let finding = !entry_find_at().is_empty();
    if watch.is_empty() && !finding {
        return;
    }
    // (Each hash named once.)
    static NAMES: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);
    let named = {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        let names = names.get_or_insert_with(Default::default);
        names.entry(hash.to_owned()).or_insert_with(name).clone()
    };
    if finding {
        FIND_PROGRAM.with(|p| *p.borrow_mut() = Some(format!("{named} {hash}").into()));
    }
    if !watch.is_empty() {
        entry_program_named(hash, named, container, watch);
    }
}

/// `MUD_ENTRY_FIND=<hex address>[,...]` (diagnostics, off by default,
/// 2026-12-11): every table entry of every program (and every entry a
/// program picks in its table by a root constant) whose view shows one of
/// those title addresses (its memory starts within 64 KiB after it) is said
/// once per program and place: program name and hash, user data dword,
/// byte offset, the view's dimension, format and kind. Read where tables are
/// made (`crate::draw`'s `tables`), so slots made before are seen too: the
/// zero default cube at 0xd57ae0000 that lights the shade, with no reader
/// found in `readable`.
fn entry_find_at() -> &'static [u64] {
    static AT: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    AT.get_or_init(|| {
        std::env::var("MUD_ENTRY_FIND")
            .unwrap_or_default()
            .split([',', ';', '|'])
            .filter_map(|a| {
                let a = a.trim();
                u64::from_str_radix(a.strip_prefix("0x").or_else(|| a.strip_prefix("0X")).unwrap_or(a), 16).ok()
            })
            .collect()
    })
}

std::thread_local! {
    /// The program whose tables this thread goes through now, named, for
    /// [`entry_find`].
    static FIND_PROGRAM: std::cell::RefCell<Option<std::sync::Arc<str>>> = const { std::cell::RefCell::new(None) };
}

/// Whether [`entry_find`] is asked.
pub(crate) fn entry_finding() -> bool {
    !entry_find_at().is_empty()
}

/// A table entry at byte `offset` of the table at user data dword
/// `user_data` (`picked`: one the program picks by a root constant) shows
/// `view`: said once per program and place if it shows an address asked
/// ([`entry_find_at`]).
pub(crate) fn entry_find(offset: u32, user_data: u8, picked: bool, view: Option<&crate::descriptor::View>) {
    let Some(v) = view else { return };
    let (address, format, dimension, width, height, kind) = crate::descriptor::host::view_brief(v);
    if address == 0 || !entry_find_at().iter().any(|&at| address >= at && address < at + 0x1_0000) {
        return;
    }
    let Some(program) = FIND_PROGRAM.with(|p| p.borrow().clone()) else { return };
    static SAID: std::sync::Mutex<Option<std::collections::HashSet<(std::sync::Arc<str>, u8, u32, bool)>>> = std::sync::Mutex::new(None);
    if !SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert((program.clone(), user_data, offset, picked)) {
        return;
    }
    tracing::info!(
        program = %program,
        user_data,
        offset = format_args!("{offset:#x}"),
        picked_by_root_constant = picked,
        address = format_args!("{address:#x}"),
        format,
        dimension,
        size = format_args!("{width}x{height}"),
        kind,
        "a table entry shows an address asked (MUD_ENTRY_FIND)"
    );
}

/// [`entry_program`] for a name known.
fn entry_program_named(hash: &str, name: String, container: &[u8], watch: &'static [(String, Option<String>, Vec<EntryToken>)]) {
    static KNOWN: std::sync::Mutex<Option<std::collections::HashMap<String, Option<Watched>>>> = std::sync::Mutex::new(None);
    let found = {
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let known = known.get_or_insert_with(Default::default);
        match known.get(hash) {
            Some(f) => f.clone(),
            None => {
                let lower = name.to_ascii_lowercase();
                let holds = |part: &str| {
                    let part = part.as_bytes();
                    !part.is_empty() && container.windows(part.len()).any(|w| w.eq_ignore_ascii_case(part))
                };
                let f = watch
                    .iter()
                    .find(|(n, c, _)| lower.contains(n.as_str()) && c.as_deref().is_none_or(holds))
                    .map(|(_, _, tokens)| (std::sync::Arc::<str>::from(format!("{name} {hash}")), tokens.as_slice()));
                known.insert(hash.to_owned(), f.clone());
                f
            }
        }
    };
    ENTRY_PROGRAM.with(|p| *p.borrow_mut() = found);
}

/// Whether the tables gone through now are a watched program's
/// ([`entry_program`]).
pub(crate) fn entry_watched() -> bool {
    ENTRY_PROGRAM.with(|p| p.borrow().is_some())
}

/// The textures the watched entries show ([`entry_seen`]), noted to be
/// dumped in the frames dumped whatever `MUD_DUMP_WRITERS` takes.
static WATCH_NOTED: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// What a watched entry showed last, said, by (program, user data dword,
/// byte offset).
static ENTRY_LAST: std::sync::Mutex<Option<std::collections::BTreeMap<(std::sync::Arc<str>, u8, u32), String>>> = std::sync::Mutex::new(None);

/// The table entry at byte `offset` of the table at user data dword
/// `user_data` is slot `index` (`u32::MAX`: not in a heap known), showing
/// `view`: logged when it changes ([`entry_watch`]).
pub(crate) fn entry_seen(offset: u32, user_data: u8, index: u32, view: Option<&crate::descriptor::View>) {
    let Some((program, tokens)) = ENTRY_PROGRAM.with(|p| p.borrow().clone()) else { return };
    let Some(token) = tokens.iter().find(|t| t.entry == offset && t.user_data.is_none_or(|u| u == user_data)) else { return };
    // (`MUD_RECORD_INDICES`: the records the entry's buffer holds, counted.)
    crate::slotwatch::record_indices(&program, offset, view);
    let (address, format, dimension, width, height, kind) = view.map_or((0, 0, 0, 0, 0, "none"), crate::descriptor::host::view_brief);
    // What it views, for the dwords: a constant buffer's address, a buffer
    // view's start.
    let base = match view {
        Some(crate::descriptor::View::Constant(at, _)) => Some(*at),
        Some(v) => crate::descriptor::host::buffer_range(v).map(|(at, _)| at),
        None => None,
    };
    let dwords: Vec<String> = token
        .dwords
        .iter()
        .map(|&off| {
            let mut w = [0u8; 4];
            match base {
                Some(b) if crate::host::read_into((b + u64::from(off)) as *const u8, &mut w) => {
                    let v = u32::from_le_bytes(w);
                    format!("+{off:#x}={} ({v:#010x})", f32::from_bits(v))
                }
                _ => format!("+{off:#x}=?"),
            }
        })
        .collect();
    let said = format!(
        "slot {index} {kind} {address:#x} format {format} dim {dimension} {width}x{height}{}{}{}",
        if width == 1 && height == 1 { " (1x1 default)" } else { "" },
        if dwords.is_empty() { "" } else { ": " },
        dwords.join(" ")
    );
    // (In the frames dumped, its texture too: the copy the shader reads.)
    if let Some(v) = view
        && dump_on()
        && listed(crate::queue::presented() + 1)
    {
        let texture = match v {
            crate::descriptor::View::Shader(r, _) | crate::descriptor::View::Unordered(r, _, _) => Some(*r),
            crate::descriptor::View::Placed(false, ..) => match crate::descriptor::host::placed_texture(v) {
                Some(crate::descriptor::View::Shader(r, _)) => Some(r),
                _ => None,
            },
            _ => None,
        };
        if let Some(r) = texture.filter(|&r| r != 0 && crate::resource::buffer_bytes(r as crate::object::This).is_none()) {
            note_target(r as crate::object::This);
            let mut noted = WATCH_NOTED.lock().unwrap_or_else(|e| e.into_inner());
            if !noted.contains(&r) && noted.len() < 256 {
                noted.push(r);
            }
        }
    }
    let mut last = ENTRY_LAST.lock().unwrap_or_else(|e| e.into_inner());
    let last = last.get_or_insert_with(Default::default);
    let key = (program.clone(), user_data, offset);
    if last.get(&key) != Some(&said) {
        tracing::info!(program = %program, user_data, offset = format_args!("{offset:#x}"), what = %said, "table entry watched: changed (MUD_ENTRY_WATCH)");
        last.insert(key, said);
    }
    static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ms = crate::host::now_ms();
    let was = SAID.load(std::sync::atomic::Ordering::Relaxed);
    if ms.saturating_sub(was) >= 1000 && SAID.compare_exchange(was, ms, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_ok() {
        let all: Vec<String> = last.iter().map(|((p, ud, off), s)| format!("{p} u{ud} +{off:#x}: {s}")).collect();
        tracing::info!("table entries watched (MUD_ENTRY_WATCH): {}", all.join("; "));
    }
}

/// The programs that wrote other textures over target `resource`'s memory
/// in the frame (`writers`: [`WRITERS`] as taken), each with that texture.
fn writers_over(resource: usize, writers: &[(usize, Vec<std::sync::Arc<str>>)]) -> String {
    let Some((at, len)) = crate::texture::title_span(resource as crate::object::This, 0).filter(|s| s.1 > 0) else { return String::new() };
    writers
        .iter()
        .filter(|(r, _)| *r != resource)
        .filter_map(|(r, names)| {
            let (a, l) = crate::texture::title_span(*r as crate::object::This, 0)?;
            (l > 0 && a < at + len && at < a + l).then(|| format!("{r:#x} at {a:#x}: {}", names.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" | ")))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The programs that read title memory through buffer views in the frames
/// dumped: (address, bytes) and the programs ([`note_buffer_reader`]).
static BUFFER_READERS: std::sync::Mutex<Vec<((u64, u64), Vec<std::sync::Arc<str>>)>> = std::sync::Mutex::new(Vec::new());

/// Notes that the program this thread binds ([`writer_is`]) reads `len`
/// bytes of title memory at `address` through a buffer view in the frame
/// being built.
pub(crate) fn note_buffer_reader(address: u64, len: u64) {
    if len == 0 || !dump_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let Some(reader) = WRITER.with(|w| w.borrow().clone()) else { return };
    let mut r = BUFFER_READERS.lock().unwrap_or_else(|e| e.into_inner());
    let at = match r.iter().position(|(range, _)| *range == (address, len)) {
        Some(at) => at,
        None => {
            if r.len() >= 16384 {
                return;
            }
            r.push(((address, len), Vec::new()));
            r.len() - 1
        }
    };
    if !r[at].1.iter().any(|n| n == &reader) {
        r[at].1.push(reader);
    }
}

/// The programs that read target `resource`'s memory through buffer views
/// ([`BUFFER_READERS`]).
fn buffer_readers_of(resource: usize) -> String {
    let Some((at, len)) = crate::texture::title_span(resource as crate::object::This, 0).filter(|s| s.1 > 0) else { return String::new() };
    let r = BUFFER_READERS.lock().unwrap_or_else(|e| e.into_inner());
    let mut names: Vec<String> = r
        .iter()
        .filter(|((a, l), _)| *a < at + len && at < a + l)
        .flat_map(|(_, n)| n.iter().map(|n| n.to_string()))
        .collect();
    names.sort_unstable();
    names.dedup();
    names.join(" | ")
}

/// The readers of target `resource` ([`READERS`]): of the texture itself,
/// and of other textures over its memory (each with that texture).
fn readers_of(resource: usize) -> (String, String) {
    let r = READERS.lock().unwrap_or_else(|e| e.into_inner());
    let own: Vec<String> = r.iter().filter(|(t, _, _)| *t == resource).flat_map(|(_, _, n)| n.iter().map(|n| n.to_string())).collect();
    let span = crate::texture::title_span(resource as crate::object::This, 0).unwrap_or((0, 0));
    let others: Vec<String> = if span.1 == 0 {
        Vec::new()
    } else {
        r.iter()
            .filter(|(t, (at, len), _)| *t != resource && *len > 0 && *at < span.0 + span.1 && span.0 < at + len)
            .map(|(t, (at, _), n)| {
                format!("{:#x} at {at:#x}: {}", t, n.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" | "))
            })
            .collect()
    };
    (if own.is_empty() { "(none)".to_owned() } else { own.join(" | ") }, others.join("; "))
}

std::thread_local! {
    /// The program whose views this thread makes now ([`writer_is`]).
    static WRITER: std::cell::RefCell<Option<std::sync::Arc<str>>> = const { std::cell::RefCell::new(None) };
}

/// The program whose draw or dispatch this thread binds now, named by
/// `name` when the frame is one whose targets are dumped.
pub(crate) fn writer_is(name: impl FnOnce() -> std::sync::Arc<str>) {
    if !dump_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let name = name();
    WRITER.with(|w| *w.borrow_mut() = Some(name));
}

/// The buffers the frames dumped write through unordered access (title
/// address, length, their host copy) with their writers, kept as targets
/// are ([`TARGETS`], [`WRITERS`]) and dumped with them ([`dump_buffers`]).
static BUFFERS: std::sync::Mutex<Vec<(u64, u64, std::sync::Arc<crate::shadow::Shadow>, Vec<std::sync::Arc<str>>)>> =
    std::sync::Mutex::new(Vec::new());

/// The most buffers [`BUFFERS`] notes (2026-12-11: 512 left the GI's virtual
/// tables out of runs PT4 and PT5, noted after the list was full).
const BUFFERS_MOST: usize = 2048;

/// Buffers not noted for want of room ([`BUFFERS_MOST`]), said with the dumps.
static BUFFERS_LEFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Notes `len` bytes at title `address` of host copy `shadow`, which the
/// program this thread binds ([`writer_is`]) writes through unordered access.
pub(crate) fn note_buffer(shadow: &std::sync::Arc<crate::shadow::Shadow>, address: u64, len: u64) {
    if !dump_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let Some(writer) = WRITER.with(|w| w.borrow().clone()) else { return };
    let mut b = BUFFERS.lock().unwrap_or_else(|e| e.into_inner());
    let full = b.len() >= BUFFERS_MOST;
    match b.iter_mut().find(|e| e.0 == address && e.1 == len) {
        Some(e) => {
            if !e.3.contains(&writer) && e.3.len() < 8 {
                e.3.push(writer);
            }
        }
        None if !full => b.push((address, len, shadow.clone(), vec![writer])),
        None => {
            BUFFERS_LEFT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Our host copy's 32-bit words (`ours`) against title memory's at the same
/// address (`title`): how many differ, how many are zero in title memory,
/// and the first that differs (byte offset, ours, the title's). Pure.
fn against_title(ours: &[u8], title: &[u8]) -> (u64, u64, Option<(usize, u32, u32)>) {
    let word = |w: &[u8]| u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
    let (mut differ, mut zero, mut first) = (0u64, 0u64, None);
    for (i, (a, b)) in ours.chunks_exact(4).zip(title.chunks_exact(4)).enumerate() {
        let (a, b) = (word(a), word(b));
        zero += u64::from(b == 0);
        if a != b {
            differ += 1;
            if first.is_none() {
                first = Some((i * 4, a, b));
            }
        }
    }
    (differ, zero, first)
}

/// The 32-bit words of `bytes` in hex, apart by spaces. Pure.
fn words_hex(bytes: &[u8]) -> String {
    bytes
        .chunks_exact(4)
        .map(|w| format!("{:08x}", u32::from_le_bytes([w[0], w[1], w[2], w[3]])))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The most bytes of a dumped buffer whose words go on its log line
/// ([`dump_buffers`]): counters, indirect arguments, small tables.
const WORDS_LOGGED: usize = 1024;

/// The word host ray tracing's replacements hold where their translation's
/// value is undefined, with `MUD_RT_UNDEF_MARK` (`build.rs`'s `UNDEF_MARK`),
/// counted per dumped buffer ([`dump_buffers`]).
const UNDEF_MARK_WORD: u32 = 0x7FBA_DBAD;

/// The most bytes of a dumped buffer saved whole beside the frames, ours
/// and title memory's (`buf-<frame>-<address>.ours.bin`, `.title.bin`),
/// unless `MUD_DUMP_SAVE_MB` says otherwise ([`bytes_saved`]).
const BYTES_SAVED: usize = 1 << 20;

/// `MUD_DUMP_SAVE_MB=<n>` (diagnostics, 2026-12-11): buffers of up to `n`
/// MiB are saved whole with the dumps ([`dump_buffers`]), not only those of
/// up to [`BYTES_SAVED`]: the screen probes' per-ray buffers (1.6 to 10 MB)
/// for the split of their zero radiance by ray state. At most 64.
fn bytes_saved() -> usize {
    static MOST: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("MUD_DUMP_SAVE_MB")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .map_or(BYTES_SAVED, |mb| mb.clamp(1, 64) << 20)
    })
}

/// At the present of `frame`: each buffer [`note_buffer`] noted whose
/// writers `MUD_DUMP_WRITERS` takes, read back from its host copy (at most
/// 64 MiB of it) and logged as targets are: a hash, the byte mean, and the
/// blocks of 1 KiB changed against the dump before and the one before that.
///
/// Then (2026-12-11, the GI allocator's state) the same bytes against title
/// memory at the same address, read through the kernel: words that differ,
/// words zero there, the first that differs; for a buffer of at most
/// [`WORDS_LOGGED`] bytes every word of both; and for one of at most
/// [`bytes_saved`] both saved in the capture folder. A buffer the title
/// sets up on the CPU that our copy holds as zeros or stale shows as words
/// that differ; one the card writes differs by design wherever its writes
/// do not go back to title memory (`MUD_HOME_GPU` claims).
fn dump_buffers(frame: u64, keep: bool) {
    let buffers = if keep {
        BUFFERS.lock().unwrap_or_else(|e| e.into_inner()).clone()
    } else {
        std::mem::take(&mut *BUFFERS.lock().unwrap_or_else(|e| e.into_inner()))
    };
    let left = BUFFERS_LEFT.swap(0, std::sync::atomic::Ordering::Relaxed);
    if left > 0 {
        tracing::warn!(frame, noted = buffers.len(), left, most = BUFFERS_MOST, "buffer dumps: buffers written not noted, the list being full");
    }
    let Some(host) = crate::host::host() else { return };
    for (address, len, shadow, writers) in &buffers {
        let names: Vec<String> = writers.iter().map(|n| n.to_string()).collect();
        if let Some(wanted) = dump_writers()
            && !names.iter().any(|w| wanted.iter().any(|n| w.contains(n.as_str())))
        {
            continue;
        }
        let len = (*len).min(64 << 20);
        let Some(bytes) = read_buffer(host, &shadow.buffer, shadow.gpu(*address), len) else { continue };
        let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3));
        let mean = if bytes.is_empty() { 0.0 } else { bytes.iter().map(|&b| u64::from(b)).sum::<u64>() as f64 / bytes.len() as f64 };
        let grid: Vec<u8> = bytes
            .chunks(1024)
            .map(|c| (c.iter().map(|&b| u32::from(b)).sum::<u32>() / c.len().max(1) as u32) as u8)
            .collect();
        let (one, two) = blocks_changed(*address as usize | 1 << 63, &grid);
        // (Its 32-bit words as floats: NaN, infinite, zero.)
        let [words, nan, inf, zero] = word_census(&bytes);
        tracing::info!(
            frame,
            address = format_args!("{address:#x}"),
            len,
            hash = format_args!("{:08x}", hash & 0xFFFF_FFFF),
            byte_mean = format_args!("{mean:.2}"),
            words_as_floats = format_args!("{words}: NaN {nan}, infinite {inf}, zero {zero}"),
            changed_vs_last = format_args!("{one:.1}%"),
            changed_vs_two_back = format_args!("{two:.1}%"),
            writers = %names.join(" | "),
            "buffer dump: what the buffer holds at the frame's present"
        );
        let mut title = vec![0u8; bytes.len()];
        crate::host::copy_mapped(title.as_mut_ptr(), *address as usize as *const u8, title.len(), false);
        let (differ, title_zero, first) = against_title(&bytes, &title);
        let first = first.map_or_else(
            || "none".to_owned(),
            |(at, ours, theirs)| format!("+{at:#x} ours {ours:08x} title {theirs:08x}"),
        );
        let small = bytes.len() <= WORDS_LOGGED;
        // (`MUD_RT_UNDEF_MARK`: the words that are exactly the replacements'
        // undefined-value marker, 0x7FBADBAD.)
        let marked = bytes.chunks_exact(4).filter(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) == UNDEF_MARK_WORD).count();
        tracing::info!(
            frame,
            address = format_args!("{address:#x}"),
            len,
            undef_marked = marked,
            words_differing = differ,
            zero_in_title = title_zero,
            first_differing = %first,
            ours = %if small { words_hex(&bytes) } else { String::new() },
            title = %if small { words_hex(&title) } else { String::new() },
            "buffer dump: our copy against title memory at the same address"
        );
        if bytes.len() <= bytes_saved()
            && let Some(dir) = folder()
        {
            let base = dir.join(format!("buf-{frame}-{address:x}"));
            for (bytes, end) in [(&bytes, "ours.bin"), (&title, "title.bin")] {
                if let Err(error) = std::fs::write(base.with_extension(end), bytes) {
                    tracing::warn!(%error, "a buffer dump could not be saved");
                }
            }
        }
    }
}

/// `bytes` as 32-bit words read as floats: words, NaN, infinite, zero. Pure.
fn word_census(bytes: &[u8]) -> [u64; 4] {
    let mut c = [0u64; 4];
    for w in bytes.chunks_exact(4) {
        let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        c[0] += 1;
        if w & 0x7F80_0000 == 0x7F80_0000 {
            c[if w & 0x007F_FFFF != 0 { 1 } else { 2 }] += 1;
        } else if w & 0x7FFF_FFFF == 0 {
            c[3] += 1;
        }
    }
    c
}

/// A float channel's class: 0 a number, 1 NaN, 2 infinite; with whether it
/// is zero and whether negative. `bits` of a float with `exp` exponent and
/// `mant` mantissa bits (and a sign bit above them when `signed`).
fn float_class(bits: u32, exp: u32, mant: u32, signed: bool) -> (u8, bool, bool) {
    let e = (bits >> mant) & ((1 << exp) - 1);
    let m = bits & ((1 << mant) - 1);
    let negative = signed && (bits >> (exp + mant)) & 1 != 0;
    let class = if e == (1 << exp) - 1 { if m != 0 { 1 } else { 2 } } else { 0 };
    (class, e == 0 && m == 0, negative && class == 0 && !(e == 0 && m == 0))
}

/// The bytes a texel of host format `format` has, for [`keep_rows`]: the
/// one-, two- and four-channel formats of 16 and 32 bits a channel and the
/// packed 32-bit ones. Pure.
fn texel_bytes(format: u32) -> Option<usize> {
    match format {
        54..=59 => Some(2),
        23..=32 | 34..=43 | 87..=93 => Some(4),
        9..=18 => Some(8),
        _ => None,
    }
}

/// This frame's dumped targets kept whole (index, resource, format, width,
/// height, texel bytes, rows without padding), for [`cross_look`].
type Kept = Vec<(usize, usize, u32, usize, usize, usize, Vec<u8>)>;
static KEPT_ROWS: std::sync::Mutex<Kept> = std::sync::Mutex::new(Vec::new());

/// Keeps a dumped target's texels for this frame's [`cross_look`] (at most a
/// million texels each, 64 targets).
fn keep_rows(i: usize, resource: usize, format: u32, width: usize, height: usize, pitch: usize, rows: &[u8]) {
    let Some(texel) = texel_bytes(format) else { return };
    if width * height > 1 << 20 {
        return;
    }
    let mut kept = KEPT_ROWS.lock().unwrap_or_else(|e| e.into_inner());
    if kept.len() >= 64 {
        return;
    }
    let mut bytes = Vec::with_capacity(width * height * texel);
    for y in 0..height {
        if let Some(row) = rows.get(y * pitch..y * pitch + width * texel) {
            bytes.extend_from_slice(row);
        }
    }
    if bytes.len() == width * height * texel {
        kept.push((i, resource, format, width, height, texel, bytes));
    }
}

/// For each target of this frame with NaN texels (32-bit floats, or the
/// first 16-bit channel), what every other target of the same size holds at
/// those texels: of its 32-bit (or 16-bit) words there, how many are all
/// ones, 0x0000FFFF, zero, and the most common; and how many all-ones words
/// it has in all (2026-12-11: the pre-pass's skipped pixels write only its
/// 0x220 target, all ones, and leave the others as they were). Then drops
/// what was kept.
fn cross_look(frame: u64) {
    let kept = std::mem::take(&mut *KEPT_ROWS.lock().unwrap_or_else(|e| e.into_inner()));
    for (i, _, format, w, h, texel, bytes) in &kept {
        let nan_at: Vec<usize> = (0..w * h)
            .filter(|&k| {
                let t = &bytes[k * texel..];
                match format {
                    39..=41 => f32::from_le_bytes([t[0], t[1], t[2], t[3]]).is_nan(),
                    34 | 54 | 10 => {
                        let v = u16::from_le_bytes([t[0], t[1]]);
                        v & 0x7c00 == 0x7c00 && v & 0x03ff != 0
                    }
                    _ => false,
                }
            })
            .collect();
        if nan_at.is_empty() {
            continue;
        }
        for (j, _, f2, w2, h2, t2, b2) in &kept {
            if j == i || w2 != w || h2 != h {
                continue;
            }
            let word = |k: usize| -> u32 {
                let t = &b2[k * t2..];
                if *t2 == 2 { u32::from(u16::from_le_bytes([t[0], t[1]])) } else { u32::from_le_bytes([t[0], t[1], t[2], t[3]]) }
            };
            let ones = if *t2 == 2 { 0xFFFF } else { 0xFFFF_FFFF };
            let mut counts: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
            for &k in &nan_at {
                *counts.entry(word(k)).or_default() += 1;
            }
            let at = |v: u32| counts.get(&v).copied().unwrap_or(0);
            let (most, most_n) = counts.iter().map(|(&v, &n)| (v, n)).max_by_key(|&(_, n)| n).unwrap_or((0, 0));
            let all_ones = (0..w * h).filter(|&k| word(k) == ones).count();
            tracing::info!(
                frame,
                nan_target = i,
                nan_texels = nan_at.len(),
                other = j,
                other_format = f2,
                there_all_ones = at(ones),
                there_ffff = at(0xFFFF),
                there_zero = at(0),
                there_most = format_args!("{most:#x} ({most_n})"),
                other_all_ones_in_all = all_ones,
                "target dump: what a target of the same size holds at the NaN texels"
            );
        }
    }
}

/// Where the NaN texels of a float target lie (formats of the 32-bit or
/// 16-bit single or first channel: 39-41, 54, 34, 16, 10, 2): their box and
/// the column and row holding the most; `None` without any. Pure.
fn nan_where(format: u32, width: usize, height: usize, pitch: usize, rows: &[u8]) -> Option<String> {
    let (texel, half) = match format {
        39..=41 => (4, false),
        54 => (2, true),
        34 => (4, true),
        16 => (8, false),
        10 => (8, true),
        2 => (16, false),
        _ => return None,
    };
    let (mut cols, mut lines) = (vec![0u32; width], vec![0u32; height]);
    let mut n = 0u64;
    for y in 0..height {
        for x in 0..width {
            let at = y * pitch + x * texel;
            let Some(t) = rows.get(at..at + if half { 2 } else { 4 }) else { continue };
            let nan = if half {
                let h = u16::from_le_bytes([t[0], t[1]]);
                h & 0x7c00 == 0x7c00 && h & 0x03ff != 0
            } else {
                f32::from_le_bytes([t[0], t[1], t[2], t[3]]).is_nan()
            };
            if nan {
                cols[x] += 1;
                lines[y] += 1;
                n += 1;
            }
        }
    }
    if n == 0 {
        return None;
    }
    let span = |v: &[u32]| (v.iter().position(|&c| c > 0).unwrap_or(0), v.iter().rposition(|&c| c > 0).unwrap_or(0));
    let most = |v: &[u32]| v.iter().copied().enumerate().max_by_key(|&(_, c)| c).unwrap_or((0, 0));
    let ((x0, x1), (y0, y1)) = (span(&cols), span(&lines));
    let ((cx, cn), (ry, rn)) = (most(&cols), most(&lines));
    Some(format!("x {x0}..={x1}, y {y0}..={y1}; most in column {cx} ({cn}), in row {ry} ({rn})"))
}

/// The value of a float channel `bits` with `exp` exponent and `mant`
/// mantissa bits (and a sign above them when `signed`); `None` for NaN and
/// infinities. Pure.
fn float_value(bits: u32, exp: u32, mant: u32, signed: bool) -> Option<f32> {
    let e = (bits >> mant) & ((1 << exp) - 1);
    let m = (bits & ((1 << mant) - 1)) as f32 / (1u32 << mant) as f32;
    if e == (1 << exp) - 1 {
        return None;
    }
    let bias = (1i32 << (exp - 1)) - 1;
    let v = if e == 0 { m * 2f32.powi(1 - bias) } else { (1.0 + m) * 2f32.powi(e as i32 - bias) };
    let negative = signed && (bits >> (exp + mant)) & 1 != 0;
    Some(if negative { -v } else { v })
}

/// For the float formats of [`float_census`] with three or more channels
/// (2, 6, 10, 26), the luminance of each texel (Rec. 709 weights), and for
/// those of one (41, 54) its value: percentiles 1, 5, 25, 50, 95 (NaN and
/// infinities left out) and the texels below 0.001. `None` for others. Pure.
fn float_levels(format: u32, width: usize, height: usize, pitch: usize, rows: &[u8]) -> Option<[f64; 6]> {
    // (Packed formats of 32 bits a texel decoded apart: 67, R9G9B9E5 with a
    // shared exponent; 24, R10G10B10A2 in unsigned normalized values.)
    if matches!(format, 24 | 67) {
        let mut levels: Vec<f32> = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let at = y * pitch + x * 4;
                let Some(t) = rows.get(at..at + 4) else { continue };
                let w = u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
                let rgb: [f32; 3] = if format == 67 {
                    let scale = 2f32.powi((w >> 27) as i32 - 15 - 9);
                    [w & 0x1ff, (w >> 9) & 0x1ff, (w >> 18) & 0x1ff].map(|m| m as f32 * scale)
                } else {
                    [w & 0x3ff, (w >> 10) & 0x3ff, (w >> 20) & 0x3ff].map(|m| m as f32 / 1023.0)
                };
                levels.push(0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]);
            }
        }
        if levels.is_empty() {
            return None;
        }
        levels.sort_unstable_by(f32::total_cmp);
        let at = |p: f64| f64::from(levels[((levels.len() - 1) as f64 * p) as usize]);
        let dark = levels.iter().filter(|&&l| l < 0.001).count() as f64;
        return Some([at(0.01), at(0.05), at(0.25), at(0.5), at(0.95), dark]);
    }
    let (texel, channels): (usize, &[(u32, u32, u32, bool)]) = match format {
        2 => (16, &[(0, 8, 23, true), (32, 8, 23, true), (64, 8, 23, true)]),
        6 => (12, &[(0, 8, 23, true), (32, 8, 23, true), (64, 8, 23, true)]),
        10 => (8, &[(0, 5, 10, true), (16, 5, 10, true), (32, 5, 10, true)]),
        26 => (4, &[(0, 5, 6, false), (11, 5, 6, false), (22, 5, 5, false)]),
        39..=41 => (4, &[(0, 8, 23, true)]),
        54 => (2, &[(0, 5, 10, true)]),
        // (Two-channel targets: the first channel alone, e.g. 6d7f's hit
        // distance in its RG16F targets.)
        34 => (4, &[(0, 5, 10, true)]),
        16 => (8, &[(0, 8, 23, true)]),
        _ => return None,
    };
    let mut levels: Vec<f32> = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let at = y * pitch + x * texel;
            let Some(t) = rows.get(at..at + texel) else { continue };
            let word = |bit: u32| -> u32 {
                let byte = (bit / 8) as usize;
                let mut w = [0u8; 4];
                for (k, b) in w.iter_mut().enumerate() {
                    *b = t.get(byte + k).copied().unwrap_or(0);
                }
                u32::from_le_bytes(w) >> (bit % 8)
            };
            let values: Option<Vec<f32>> = channels
                .iter()
                .map(|&(bit, exp, mant, signed)| {
                    let width = exp + mant + u32::from(signed);
                    float_value(word(bit) & if width >= 32 { u32::MAX } else { (1 << width) - 1 }, exp, mant, signed)
                })
                .collect();
            let Some(v) = values else { continue };
            let level = if v.len() >= 3 { 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2] } else { v[0] };
            if level.is_finite() {
                levels.push(level);
            }
        }
    }
    if levels.is_empty() {
        return None;
    }
    levels.sort_unstable_by(f32::total_cmp);
    let at = |p: f64| f64::from(levels[((levels.len() - 1) as f64 * p) as usize]);
    let dark = levels.iter().filter(|&&l| l < 0.001).count() as f64;
    Some([at(0.01), at(0.05), at(0.25), at(0.5), at(0.95), dark])
}

/// For the float formats (host numbering: 2, 6, 16, 41 of 32-bit channels;
/// 10, 34, 54 of 16-bit; 26, R11G11B10): texels, of them with a NaN, with an
/// infinity, all zeros, with a negative channel. `None` for other formats.
/// Pure.
fn float_census(format: u32, width: usize, height: usize, pitch: usize, rows: &[u8]) -> Option<[u64; 5]> {
    // (Bytes a texel, then each channel's (bit offset, exponent bits,
    // mantissa bits, signed).)
    let (texel, channels): (usize, &[(u32, u32, u32, bool)]) = match format {
        2 => (16, &[(0, 8, 23, true), (32, 8, 23, true), (64, 8, 23, true), (96, 8, 23, true)]),
        6 => (12, &[(0, 8, 23, true), (32, 8, 23, true), (64, 8, 23, true)]),
        16 => (8, &[(0, 8, 23, true), (32, 8, 23, true)]),
        // (39 and 40: a 32-bit depth plane as it comes back, R32 typeless
        // or D32 float, read as floats.)
        39..=41 => (4, &[(0, 8, 23, true)]),
        10 => (8, &[(0, 5, 10, true), (16, 5, 10, true), (32, 5, 10, true), (48, 5, 10, true)]),
        34 => (4, &[(0, 5, 10, true), (16, 5, 10, true)]),
        54 => (2, &[(0, 5, 10, true)]),
        26 => (4, &[(0, 5, 6, false), (11, 5, 6, false), (22, 5, 5, false)]),
        _ => return None,
    };
    let mut c = [0u64; 5];
    for y in 0..height {
        for x in 0..width {
            let at = y * pitch + x * texel;
            let Some(t) = rows.get(at..at + texel) else { continue };
            let word = |bit: u32| -> u32 {
                let byte = (bit / 8) as usize;
                let mut w = [0u8; 4];
                for (k, b) in w.iter_mut().enumerate() {
                    *b = t.get(byte + k).copied().unwrap_or(0);
                }
                u32::from_le_bytes(w) >> (bit % 8)
            };
            let (mut nan, mut inf, mut zero, mut negative) = (false, false, true, false);
            for &(bit, exp, mant, signed) in channels {
                let width = exp + mant + u32::from(signed);
                let bits = word(bit) & if width >= 32 { u32::MAX } else { (1 << width) - 1 };
                let (class, is_zero, is_negative) = float_class(bits, exp, mant, signed);
                nan |= class == 1;
                inf |= class == 2;
                zero &= is_zero;
                negative |= is_negative;
            }
            c[0] += 1;
            c[1] += u64::from(nan);
            c[2] += u64::from(inf);
            c[3] += u64::from(zero);
            c[4] += u64::from(negative);
        }
    }
    Some(c)
}

/// `len` bytes of `buffer` from card address `gpu`, copied into a
/// read-back buffer on a list of ours and waited for. `None` where it
/// cannot be.
fn read_buffer(host: &crate::host::Host, buffer: &ID3D12Resource, gpu: u64, len: u64) -> Option<Vec<u8>> {
    // SAFETY: a live buffer; the offset is within it (its host copy's).
    let offset = gpu.checked_sub(unsafe { buffer.GetGPUVirtualAddress() })?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut back: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; a list of ours copying between live buffers,
    // run and waited for before the mapping is read.
    unsafe {
        host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back).ok()?;
        let back = back?;
        let list = host.new_list().ok()?;
        list.list.CopyBufferRegion(&back, 0, buffer, offset, len);
        list.close();
        host.execute(&[&list]);
        let mut data = std::ptr::null_mut();
        back.Map(0, None, Some(&mut data)).ok()?;
        let bytes = std::slice::from_raw_parts(data.cast::<u8>(), len as usize).to_vec();
        back.Unmap(0, None);
        Some(bytes)
    }
}

/// Notes that the program this thread binds ([`writer_is`]) writes title
/// texture `resource` in the frame being built ([`note_target`] notes the
/// texture itself).
pub(crate) fn note_writer(resource: crate::object::This) {
    if resource.is_null() || !dump_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let Some(writer) = WRITER.with(|w| w.borrow().clone()) else { return };
    let mut w = WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    let at = match w.iter().position(|(r, _)| *r == resource as usize) {
        Some(at) => at,
        None => {
            w.push((resource as usize, Vec::new()));
            w.len() - 1
        }
    };
    if !w[at].1.contains(&writer) && w[at].1.len() < 8 {
        w[at].1.push(writer);
    }
}

std::thread_local! {
    /// The writers of the target [`dump_one`] is dumping, for its log line.
    static LAST_WRITERS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// `MUD_DUMP_WRITERS=<part>[,<part>...]` (with `MUD_DUMP_TARGETS`): only the
/// textures whose writers' names (as `crate::host::costs::name_of` gives
/// them, a replaced program's with `[host RT <hash>]`) hold one of the parts
/// are dumped; unset: all.
fn dump_writers() -> Option<&'static Vec<String>> {
    static PARTS: std::sync::OnceLock<Option<Vec<String>>> = std::sync::OnceLock::new();
    PARTS
        .get_or_init(|| {
            let parts: Vec<String> = std::env::var("MUD_DUMP_WRITERS").ok()?.split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
            (!parts.is_empty()).then_some(parts)
        })
        .as_ref()
}

/// The means of the blocks of 16 rows by 64 bytes of `rows` (`pitch` bytes
/// apart, `height` of them), row of blocks by row of blocks. Pure.
fn block_means(rows: &[u8], pitch: usize, height: usize) -> Vec<u8> {
    const H: usize = 16;
    const W: usize = 64;
    let (across, down) = (pitch.div_ceil(W), height.div_ceil(H));
    let mut out = Vec::with_capacity(across * down);
    for by in 0..down {
        for bx in 0..across {
            let (mut sum, mut n) = (0u32, 0u32);
            for y in by * H..((by + 1) * H).min(height) {
                let start = y * pitch + bx * W;
                for &b in rows.get(start..(start + W).min((y + 1) * pitch).min(rows.len())).unwrap_or(&[]) {
                    sum += u32::from(b);
                    n += 1;
                }
            }
            out.push(sum.checked_div(n).unwrap_or(0) as u8);
        }
    }
    out
}

/// The share of blocks that differ by more than 8 (of 255) between two grids
/// of the same size, in percent; 0 for grids of other sizes. Pure.
fn changed_percent(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let changed = a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 8).count();
    100.0 * changed as f64 / a.len() as f64
}

/// The last two block grids dumped of each target, by resource.
static GRIDS: std::sync::Mutex<Vec<(usize, Vec<u8>, Vec<u8>)>> = std::sync::Mutex::new(Vec::new());

/// `grid` of target `resource` against the one dumped before and the one
/// before that ([`changed_percent`]), then kept as the latest.
fn blocks_changed(resource: usize, grid: &[u8]) -> (f64, f64) {
    let mut grids = GRIDS.lock().unwrap_or_else(|e| e.into_inner());
    match grids.iter_mut().find(|g| g.0 == resource) {
        Some(g) => {
            let result = (changed_percent(grid, &g.1), changed_percent(grid, &g.2));
            g.2 = std::mem::replace(&mut g.1, grid.to_vec());
            result
        }
        None => {
            grids.push((resource, grid.to_vec(), Vec::new()));
            (0.0, 0.0)
        }
    }
}

fn dump_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| folder().is_some() && crate::switch::on("MUD_DUMP_TARGETS"))
}

/// Notes a title texture the frame being built renders to or writes.
pub(crate) fn note_target(resource: crate::object::This) {
    if resource.is_null() || !dump_on() || !listed(crate::queue::presented() + 1) {
        return;
    }
    let mut targets = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    if !targets.iter().any(|&(r, _)| r == resource as usize)
        && let Some(copy) = crate::resource::host_copy(resource)
    {
        targets.push((resource as usize, copy));
    }
}

/// At the present of frame `frame`: saves the noted targets.
pub(crate) fn dump_targets(frame: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    // Inside `MUD_DUMP_AT`'s window, what was noted is kept for the window's
    // next frames too: each of its frames dumps every texture noted so far,
    // so the same textures are compared frame by frame (with the lists
    // translated a frame behind, the noting alternated between 500 and 0
    // textures a frame, run of 15:10).
    let keep = in_window(frame + 1, DUMP_FROM.load(std::sync::atomic::Ordering::Relaxed), dump_at().map_or(0, |(_, n)| n));
    let (targets, writers) = if keep {
        (TARGETS.lock().unwrap_or_else(|e| e.into_inner()).clone(), WRITERS.lock().unwrap_or_else(|e| e.into_inner()).clone())
    } else {
        (
            std::mem::take(&mut *TARGETS.lock().unwrap_or_else(|e| e.into_inner())),
            std::mem::take(&mut *WRITERS.lock().unwrap_or_else(|e| e.into_inner())),
        )
    };
    // (The readers are dropped as the targets are, after this frame's dumps.)
    let readers_go = !keep;
    tracing::info!(frame, noted = targets.len(), with_writers = writers.len(), "target dumps: the textures noted for this frame");
    // (Nothing is noted without a capture folder: D1 of 2026-12-11 asked
    // for dumps without `MUD_CAPTURE` and got three frames of none.)
    if !dump_on() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("target dumps: nothing is noted or saved without a capture folder (MUD_CAPTURE=<folder>) and MUD_DUMP_TARGETS=1"));
        return;
    }
    dump_buffers(frame, keep);
    let Some(host) = crate::host::host() else { return };
    // (`MUD_PIXEL_TRACE=auto`: the pixels picked before any target is
    // traced, from the scene's colour.)
    if pick_due(frame) {
        pick_from_scene(host, &targets, &writers, frame);
    }
    for (i, (resource, copy)) in targets.iter().enumerate() {
        let by: Vec<String> =
            writers.iter().find(|(r, _)| r == resource).map(|(_, w)| w.iter().map(|n| n.to_string()).collect()).unwrap_or_default();
        // (`MUD_DUMP_WRITERS`: only the textures one of the named programs
        // writes, so that the frames dumped stall little.)
        let watched = WATCH_NOTED.lock().unwrap_or_else(|e| e.into_inner()).contains(resource);
        if let Some(wanted) = dump_writers()
            && !watched
            && !by.iter().any(|w| wanted.iter().any(|n| w.contains(n.as_str())))
        {
            continue;
        }
        LAST_WRITERS.with(|l| {
            *l.borrow_mut() = match (by.is_empty(), watched) {
                (true, true) => "(a watched entry's texture)".to_owned(),
                (true, false) => "(render target or depth)".to_owned(),
                _ => by.join(" | "),
            }
        });
        let texture = &copy.texture;
        // SAFETY: a live resource.
        let d = unsafe { texture.GetDesc() };
        if d.SampleDesc.Count > 1 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
            continue;
        }
        // Every submission has run; the dump's list moves it there and back.
        let state = copy.state.load(Relaxed);
        dump_one(host, texture, state, frame, i, *resource as crate::object::This, &d);
        let (own, others) = readers_of(*resource);
        let buffers = buffer_readers_of(*resource);
        let over = writers_over(*resource, &writers);
        tracing::info!(frame, i, ?resource, readers = %own, through_other_textures = %others, through_buffers = %buffers, written_through_other_textures = %over, "target dump: who reads it in the frame");
    }
    // (`MUD_DEFAULT_VOLUME_FILL`, `MUD_DEFAULT_CUBE_FILL`: who reads the
    // tiny textures given a texel, 2026-12-11: they lit the black shade.)
    let filled = crate::texture::DEFAULT_FILLED_AT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !filled.is_empty() {
        let r = READERS.lock().unwrap_or_else(|e| e.into_inner());
        for (memory, cube) in filled {
            let mut names: Vec<String> = r
                .iter()
                .filter(|(_, (at, len), _)| *len > 0 && *at <= memory && memory < at + len)
                .flat_map(|(_, _, n)| n.iter().map(|n| n.to_string()))
                .collect();
            names.sort_unstable();
            names.dedup();
            tracing::info!(frame, memory = format_args!("{memory:#x}"), kind = if cube { "cube" } else { "volume" }, readers = %names.join(" | "), "target dump: who reads a tiny texture given a texel");
        }
    }
    cross_look(frame);
    if readers_go {
        READERS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        BUFFER_READERS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

fn dump_one(
    host: &crate::host::Host,
    texture: &ID3D12Resource,
    state: u32,
    frame: u64,
    i: usize,
    resource: crate::object::This,
    d: &D3D12_RESOURCE_DESC,
) {
    let Ok(list) = host.new_list() else { return };
    let state = D3D12_RESOURCE_STATES(crate::host::legal_state(texture, state) as i32);
    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list of ours and a live texture.
    let read = unsafe {
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, state, copy)]);
        }
        let read = read_back(&host.device, &list.list, texture);
        // The stencil plane of a depth-stencil target, which the title's
        // lighting reads (material class in the low bits; 0x08 "inside a
        // room", which the lamps of a room are multiplied by): the plane
        // after the depth plane of a one-level, one-slice texture.
        let stencil = (matches!(d.Format.0, 19..=22 | 44..=47)
            && d.MipLevels == 1
            && d.DepthOrArraySize == 1)
            .then(|| read_back_of(&host.device, &list.list, texture, 1))
            .flatten();
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, copy, state)]);
        }
        (read, stencil)
    };
    let (read, stencil) = read;
    list.close();
    host.execute(&[&list]);
    if let Some((buffer, footprint)) = stencil {
        stencil_values(&buffer, &footprint, frame, resource);
    }
    let Some((buffer, footprint)) = read else { return };
    let f = footprint.Footprint;
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let pitch = f.RowPitch as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * f.Height as usize);
        // A 24-bit depth plane comes back as 32-bit words: which depth values
        // (low 24 bits) and which top bytes it holds, the most common first.
        if matches!(d.Format.0, 44..=47) {
            let mut depths = std::collections::HashMap::<u32, u32>::new();
            let mut tops = std::collections::HashMap::<u32, u32>::new();
            for y in 0..f.Height as usize {
                for x in 0..f.Width as usize {
                    let at = y * pitch + x * 4;
                    let w = u32::from_le_bytes(rows[at..at + 4].try_into().unwrap_or([0; 4]));
                    *depths.entry(w & 0xff_ffff).or_default() += 1;
                    *tops.entry(w >> 24).or_default() += 1;
                }
            }
            let most = |m: std::collections::HashMap<u32, u32>| {
                let mut v: Vec<(u32, u32)> = m.into_iter().collect();
                v.sort_by_key(|e| std::cmp::Reverse(e.1));
                (v.len(), v.into_iter().take(12).collect::<Vec<_>>())
            };
            tracing::info!(?resource, depths = ?most(depths), top_bytes = ?most(tops), "24-bit depth plane values (value, texels)");
        }
        // Its raw bytes, row by row: a hash and the mean of
        // every byte, to compare the same target frame to frame whatever its
        // format (2026-12-10, the frame-to-frame flicker of host RT).
        {
            // (Whole pitched rows: the read-back buffer is new, its padding
            // the same from frame to frame.)
            let row = pitch;
            let (mut hash, mut sum, mut n) = (0xcbf2_9ce4_8422_2325u64, 0u64, 0u64);
            for y in 0..f.Height as usize {
                for &b in &rows[y * pitch..(y * pitch + row).min(rows.len())] {
                    hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
                    sum += u64::from(b);
                    n += 1;
                }
            }
            let writers = LAST_WRITERS.with(|l| l.borrow().clone());
            // Where it changed: the mean of each block of 16 rows by 64 bytes,
            // against the same target's blocks one and two dumps before (a
            // region that flips frame to frame changes against the one before
            // and not against the one before that).
            let grid = block_means(rows, pitch, f.Height as usize);
            let (one, two) = blocks_changed(resource as usize, &grid);
            // (Float formats: texels with a NaN, an infinity, all zeros, a
            // negative channel; the black speckles of 2026-12-11.)
            let floats = float_census(f.Format.0 as u32, f.Width as usize, f.Height as usize, pitch, rows)
                .map_or_else(String::new, |[all, nan, inf, zero, negative]| {
                    format!("texels {all}: NaN {nan}, infinite {inf}, all zero {zero}, negative {negative}")
                });
            // (And how bright: percentiles of the texels' luminance, or of
            // their one channel.)
            // (Where its NaN texels are: their box, the columns and rows
            // holding most, 2026-12-11: 359 NaN in a 640x360 target.)
            // (Kept for this frame's cross-look at the NaN texels.)
            keep_rows(i, resource as usize, f.Format.0 as u32, f.Width as usize, f.Height as usize, pitch, rows);
            let floats = match nan_where(f.Format.0 as u32, f.Width as usize, f.Height as usize, pitch, rows) {
                Some(w) => format!("{floats}; NaN at {w}"),
                None => floats,
            };
            let floats = match float_levels(f.Format.0 as u32, f.Width as usize, f.Height as usize, pitch, rows) {
                Some([p1, p5, p25, p50, p95, dark]) => {
                    format!("{floats}; level p1 {p1:.4}, p5 {p5:.4}, p25 {p25:.4}, p50 {p50:.4}, p95 {p95:.4}, below 0.001: {dark}")
                }
                None => floats,
            };
            tracing::info!(
                frame,
                i,
                ?resource,
                size = format_args!("{}x{}", d.Width, d.Height),
                format = d.Format.0,
                hash = format_args!("{:08x}", hash & 0xFFFF_FFFF),
                byte_mean = format_args!("{:.2}", if n > 0 { sum as f64 / n as f64 } else { 0.0 }),
                changed_vs_last = format_args!("{one:.1}%"),
                changed_vs_two_back = format_args!("{two:.1}%"),
                %floats,
                %writers,
                "target dump: what the target holds at the frame's present"
            );
        }
        // (`MUD_PIXEL_TRACE`: its texel at the pixel asked for.)
        pixel_line(frame, i, resource, f.Format.0 as u32, f.Width, f.Height, pitch, rows);
        let png = std::env::var_os("MUD_DUMP_PNG").is_none_or(|v| v != "0");
        if !png {
            // (`MUD_DUMP_PNG=0`: the line alone.)
        } else if let Some(rgba) = to_rgba(f.Format.0 as u32, f.Width as usize, f.Height as usize, pitch, rows) {
            let name = format!(
                "frame-{frame}-{i:02}-{resource:?}-{}x{}-f{}",
                d.Width, d.Height, d.Format.0
            );
            save_as(&name, f.Width, f.Height, f.Width as usize * 4, false, &rgba);
        } else {
            tracing::info!(format = f.Format.0, ?resource, "target not dumped: format");
        }
        buffer.Unmap(0, None);
    }
}

/// Logs which values a stencil plane read back by [`read_back_of`] holds
/// (the most common first), how many texels have each of its bits, and the
/// box of the texels with bit 3 (0x08).
fn stencil_values(
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    frame: u64,
    resource: crate::object::This,
) {
    let f = footprint.Footprint;
    let (w, h, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows of
    // one byte a texel, the last row without its padding.
    unsafe {
        if h == 0 || w == 0 || buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * (h - 1) + w);
        let mut values = [0u32; 256];
        let mut bits = [0u32; 8];
        // Left, top, right, bottom of the texels with bit 3.
        let mut inside = [u32::MAX, u32::MAX, 0, 0];
        for y in 0..h {
            for (x, &v) in rows[y * pitch..y * pitch + w].iter().enumerate() {
                values[usize::from(v)] += 1;
                for (bit, count) in bits.iter_mut().enumerate() {
                    *count += u32::from(v >> bit & 1);
                }
                if v & 8 != 0 {
                    inside = [
                        inside[0].min(x as u32),
                        inside[1].min(y as u32),
                        inside[2].max(x as u32),
                        inside[3].max(y as u32),
                    ];
                }
            }
        }
        let mut most: Vec<(usize, u32)> = values
            .iter()
            .copied()
            .enumerate()
            .filter(|v| v.1 != 0)
            .collect();
        most.sort_by_key(|v| std::cmp::Reverse(v.1));
        most.truncate(16);
        tracing::info!(
            frame,
            ?resource,
            width = w,
            height = h,
            values = ?most,
            texels_with_bit = ?bits,
            bit3_box = ?inside,
            "stencil plane values (value, texels)"
        );
        buffer.Unmap(0, None);
    }
}

/// `MUD_PIXEL_TRACE=<x>,<y>[,<frame>]` (with the target dumps:
/// `MUD_CAPTURE`, `MUD_DUMP_TARGETS=1`, `MUD_DUMP_AT`; off unless set): in
/// each dumped frame (or that frame alone), the texel of every target dumped
/// that maps to screen pixel (`x`, `y`) of the output (scaled by the target's
/// size against the output's, `MUD_PIXEL_TRACE_SCREEN=<w>x<h>` or the
/// presented frame's), decoded, in the order the frame first wrote the
/// targets, with their writers: where a pixel of the shade goes to zero
/// (direct light, indirect diffuse, sky, occlusion, the combine's inputs and
/// output; 2026-12-11, the black shade with ray tracing on). The presented
/// frame's own pixel is said too. Arrays and cubes: their first slice.
///
/// Several pixels: split by '/' (`640,900/1900,1000`). `auto[,<frame>]`
/// (alone or with given pixels): the player faces another way each launch,
/// so the frame's own are picked ([`pick_pixels`]: the 3 darkest of the
/// lower 60%, 100 pixels apart, and a lit one) from the scene's colour (the
/// largest target `ApplyCombinedDeferred` writes, read before any target is
/// traced: the presented frame is read after the targets), else from the
/// presented frame, for the frames after; kept for 16 frames, so the frames
/// of a dump window are traced at the same pixels. Each line says its pixel
/// and what it is (`given`, `dark1`..`dark3`, `lit`).
fn pixel_trace() -> Option<&'static TraceAsk> {
    static ASK: std::sync::OnceLock<Option<TraceAsk>> = std::sync::OnceLock::new();
    ASK.get_or_init(|| parse_trace(&std::env::var("MUD_PIXEL_TRACE").ok()?)).as_ref()
}

/// What `MUD_PIXEL_TRACE` asks ([`pixel_trace`]).
#[derive(Debug, PartialEq)]
struct TraceAsk {
    /// The pixels given.
    given: Vec<(u32, u32)>,
    /// `auto`: pixels picked in the frame too.
    auto: bool,
    /// The one frame traced (none: every frame dumped).
    frame: Option<u64>,
}

/// `MUD_PIXEL_TRACE`'s text: items split by '/', each `<x>,<y>[,<frame>]`
/// or `auto[,<frame>]` (the last frame given counts). Pure.
fn parse_trace(text: &str) -> Option<TraceAsk> {
    let mut ask = TraceAsk { given: Vec::new(), auto: false, frame: None };
    for item in text.split('/') {
        let mut parts = item.split(',').map(str::trim);
        let Some(first) = parts.next().filter(|p| !p.is_empty()) else { continue };
        if first.eq_ignore_ascii_case("auto") {
            ask.auto = true;
        } else {
            let (Ok(x), Some(Ok(y))) = (first.parse::<u32>(), parts.next().map(str::parse::<u32>)) else { continue };
            ask.given.push((x, y));
        }
        if let Some(Ok(frame)) = parts.next().map(str::parse::<u64>) {
            ask.frame = Some(frame);
        }
    }
    (ask.auto || !ask.given.is_empty()).then_some(ask)
}

/// `MUD_PIXEL_TRACE=auto`'s pixels: the frame they were picked at, and
/// each pixel (output's) with what it is and its luma there.
type Picks = Vec<(u32, u32, &'static str, f32)>;
static PICKED: std::sync::Mutex<(u64, Picks)> = std::sync::Mutex::new((0, Vec::new()));

/// The pixels [`pixel_trace`] traces at frame `frame`, with what each is;
/// none outside the frame asked for.
fn trace_pixels(frame: u64) -> Vec<(u32, u32, &'static str)> {
    let Some(ask) = pixel_trace() else { return Vec::new() };
    if ask.frame.is_some_and(|w| w != frame) {
        return Vec::new();
    }
    let mut pixels: Vec<(u32, u32, &'static str)> = ask.given.iter().map(|&(x, y)| (x, y, "given")).collect();
    if ask.auto {
        pixels.extend(PICKED.lock().unwrap_or_else(|e| e.into_inner()).1.iter().map(|&(x, y, what, _)| (x, y, what)));
    }
    pixels
}

/// Whether `MUD_PIXEL_TRACE=auto` picks its pixels at frame `frame`: none
/// picked yet, or the last more than 16 frames before.
fn pick_due(frame: u64) -> bool {
    let Some(ask) = pixel_trace() else { return false };
    if !ask.auto || ask.frame.is_some_and(|w| w != frame) {
        return false;
    }
    let picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    picked.1.is_empty() || frame > picked.0 + 16
}

/// Keeps and says the pixels picked at frame `frame` from `from`.
fn keep_picks(frame: u64, from: &str, picks: Picks) {
    let said: Vec<String> = picks.iter().map(|(x, y, what, l)| format!("{what} {x},{y} luma {l:.5}")).collect();
    tracing::info!(frame, from, picks = %said.join("; "), "pixel trace: the pixels picked (MUD_PIXEL_TRACE=auto)");
    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = (frame, picks);
}

/// [`pixel_trace`]'s picks, from a picture `width` x `height` whose luma at
/// `(x, y)` `luma` gives, shown on an output `sw` x `sh` (the picks are the
/// output's pixels): of its lower 60% (sampled every `width / 640` texels),
/// the 3 darkest at least 100 output pixels apart (`dark1`..`dark3`; a
/// luma not finite counts as 0: it shows black), and a lit one, at the 90th
/// percentile of luma (`lit`). Pure.
fn pick_pixels(width: u32, height: u32, (sw, sh): (u32, u32), luma: impl Fn(u32, u32) -> f32) -> Picks {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let step = (width / 640).max(1);
    let to_screen = |x: u32, y: u32| {
        (
            ((2 * u64::from(x) + 1) * u64::from(sw) / (2 * u64::from(width))) as u32,
            ((2 * u64::from(y) + 1) * u64::from(sh) / (2 * u64::from(height))) as u32,
        )
    };
    let mut samples = Vec::new();
    for y in (height * 2 / 5..height).step_by(step as usize) {
        for x in (0..width).step_by(step as usize) {
            let l = luma(x, y);
            samples.push((if l.is_finite() { l } else { 0.0 }, x, y));
        }
    }
    if samples.is_empty() {
        return Vec::new();
    }
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut picks: Picks = Vec::new();
    for &(l, x, y) in &samples {
        if picks.len() == 3 {
            break;
        }
        let (px, py) = to_screen(x, y);
        let apart = picks.iter().all(|&(qx, qy, _, _)| {
            let (dx, dy) = (f64::from(px) - f64::from(qx), f64::from(py) - f64::from(qy));
            dx * dx + dy * dy >= 100.0 * 100.0
        });
        if apart {
            picks.push((px, py, ["dark1", "dark2", "dark3"][picks.len()], l));
        }
    }
    let (l, x, y) = samples[(samples.len() * 9 / 10).min(samples.len() - 1)];
    let (px, py) = to_screen(x, y);
    picks.push((px, py, "lit", l));
    picks
}

/// A texel's colour for [`pick_pixels`] (`format`, its bytes `b`; a typeless
/// format as its float or unorm one); none for a format not a colour here.
/// Pure.
fn rgb_of(format: u32, b: &[u8]) -> Option<[f32; 3]> {
    let u32_at = |i: usize| b.get(i..i + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes);
    let u16_at = |i: usize| b.get(i..i + 2).and_then(|s| s.try_into().ok()).map(u16::from_le_bytes);
    let format = match format {
        1 => 2,
        9 => 10,
        23 => 24,
        f => f,
    };
    Some(match format {
        2 => [f32::from_bits(u32_at(0)?), f32::from_bits(u32_at(4)?), f32::from_bits(u32_at(8)?)],
        10 => [half(u16_at(0)?), half(u16_at(2)?), half(u16_at(4)?)],
        11 => [u16_at(0)?, u16_at(2)?, u16_at(4)?].map(|v| f32::from(v) / 65535.0),
        // (89: 10:10:10:2 too, not B8G8R8A8.)
        24 | 25 | 89 => {
            let w = u32_at(0)?;
            [w & 0x3ff, (w >> 10) & 0x3ff, (w >> 20) & 0x3ff].map(|c| c as f32 / 1023.0)
        }
        26 => {
            let w = u32_at(0)?;
            [small_float(w & 0x7ff, 6), small_float((w >> 11) & 0x7ff, 6), small_float(w >> 22, 5)]
        }
        27..=29 => [*b.first()?, *b.get(1)?, *b.get(2)?].map(|v| f32::from(v) / 255.0),
        87 | 88 | 90..=93 => [*b.get(2)?, *b.get(1)?, *b.first()?].map(|v| f32::from(v) / 255.0),
        67 => {
            let w = u32_at(0)?;
            let e = 2f32.powi((w >> 27) as i32 - 15 - 9);
            [w & 0x1ff, (w >> 9) & 0x1ff, (w >> 18) & 0x1ff].map(|m| m as f32 * e)
        }
        _ => return None,
    })
}

/// Rec. 709 luma of a colour.
fn luma_of([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// `MUD_PIXEL_TRACE=auto`, at frame `frame`'s target dumps (before any is
/// traced): picks the pixels from the scene's colour, the largest colour
/// target of `targets` a program named `ApplyCombinedDeferred` writes
/// (`writers`), read back now.
fn pick_from_scene(
    host: &crate::host::Host,
    targets: &[(usize, std::sync::Arc<crate::resource::HostTexture>)],
    writers: &[(usize, Vec<std::sync::Arc<str>>)],
    frame: u64,
) {
    const SCENE: &str = "ApplyCombinedDeferred";
    let mut best: Option<(u64, usize, &crate::resource::HostTexture, D3D12_RESOURCE_DESC)> = None;
    for (resource, copy) in targets {
        if !writers.iter().any(|(r, w)| r == resource && w.iter().any(|n| n.contains(SCENE))) {
            continue;
        }
        // SAFETY: a live resource.
        let d = unsafe { copy.texture.GetDesc() };
        if d.SampleDesc.Count > 1 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || rgb_of(d.Format.0 as u32, &[0; 16]).is_none() {
            continue;
        }
        let area = d.Width * u64::from(d.Height);
        if best.as_ref().is_none_or(|b| area > b.0) {
            best = Some((area, *resource, copy, d));
        }
    }
    let Some((_, resource, copy, d)) = best else {
        tracing::info!(
            frame,
            writer = SCENE,
            "pixel trace: no scene-colour target to pick from; the presented frame picks them, for the frames after (MUD_PIXEL_TRACE=auto)"
        );
        return;
    };
    let texture = &copy.texture;
    let state = copy.state.load(std::sync::atomic::Ordering::Relaxed);
    let Ok(list) = host.new_list() else { return };
    let state = D3D12_RESOURCE_STATES(crate::host::legal_state(texture, state) as i32);
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list of ours and a live texture.
    let read = unsafe {
        if state != source {
            list.list.ResourceBarrier(&[crate::host::transition(texture, state, source)]);
        }
        let read = read_back(&host.device, &list.list, texture);
        if state != source {
            list.list.ResourceBarrier(&[crate::host::transition(texture, source, state)]);
        }
        read
    };
    list.close();
    host.execute(&[&list]);
    let Some((buffer, footprint)) = read else { return };
    let f = footprint.Footprint;
    let format = d.Format.0 as u32;
    let bytes = match format {
        1 | 2 => 16,
        9..=11 => 8,
        _ => texel_bytes(format).unwrap_or(4),
    };
    let output = output_size().unwrap_or((f.Width, f.Height));
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let pitch = f.RowPitch as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * f.Height as usize);
        let picks = pick_pixels(f.Width, f.Height, output, |x, y| {
            let at = y as usize * pitch + x as usize * bytes;
            rows.get(at..at + bytes).and_then(|t| rgb_of(format, t)).map_or(0.0, luma_of)
        });
        buffer.Unmap(0, None);
        let from = format!("the scene colour {:#x} ({}x{}, format {format}, {SCENE})", resource, f.Width, f.Height);
        keep_picks(frame, &from, picks);
    }
}

/// The output's size for [`pixel_trace`]: `MUD_PIXEL_TRACE_SCREEN`, else the
/// last presented frame saved (0: not known yet).
static OUTPUT_SIZE: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];

fn output_size() -> Option<(u32, u32)> {
    static GIVEN: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    if let Some(given) = *GIVEN.get_or_init(|| {
        let text = std::env::var("MUD_PIXEL_TRACE_SCREEN").ok()?;
        let (w, h) = text.trim().split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    }) {
        return Some(given);
    }
    let [w, h] = OUTPUT_SIZE.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed));
    (w > 0 && h > 0).then_some((w, h))
}

/// The texel at `(x, y)` of `format` in `bytes`, decoded (floats, normalized
/// values, integers; raw bytes for a format not known here).
fn decode_texel(format: u32, b: &[u8]) -> String {
    let u32_at = |i: usize| u32::from_le_bytes(b.get(i..i + 4).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]));
    let u16_at = |i: usize| u16::from_le_bytes(b.get(i..i + 2).and_then(|s| s.try_into().ok()).unwrap_or([0; 2]));
    let f32s = |n: usize| (0..n).map(|k| f32::from_bits(u32_at(4 * k))).collect::<Vec<_>>();
    let halves = |n: usize| (0..n).map(|k| half(u16_at(2 * k))).collect::<Vec<_>>();
    let unorm8 = |n: usize| b.iter().take(n).map(|&v| f32::from(v) / 255.0).collect::<Vec<_>>();
    let unorm16 = |n: usize| (0..n).map(|k| f32::from(u16_at(2 * k)) / 65535.0).collect::<Vec<_>>();
    match format {
        2 => format!("float4 {:?}", f32s(4)),
        3 => format!("uint4 {:?}", (0..4).map(|k| u32_at(4 * k)).collect::<Vec<_>>()),
        10 => format!("half4 {:?}", halves(4)),
        11 => format!("unorm16x4 {:?}", unorm16(4)),
        16 => format!("float2 {:?}", f32s(2)),
        24 | 25 => {
            let w = u32_at(0);
            format!("unorm10x3+2 {:?}", [w & 0x3ff, (w >> 10) & 0x3ff, (w >> 20) & 0x3ff].map(|c| c as f32 / 1023.0))
        }
        26 => {
            let w = u32_at(0);
            format!("r11g11b10 {:?}", [small_float(w & 0x7ff, 6), small_float((w >> 11) & 0x7ff, 6), small_float(w >> 22, 5)])
        }
        27..=29 | 87..=93 => format!("unorm8x4 {:?}", unorm8(4)),
        34 => format!("half2 {:?}", halves(2)),
        35 => format!("unorm16x2 {:?}", unorm16(2)),
        39..=41 => format!("float {}", f32::from_bits(u32_at(0))),
        42 | 43 => {
            // (Also as R9G9B9E5: the title packs light in R32_UINT so.)
            let w = u32_at(0);
            let e = 2f32.powi((w >> 27) as i32 - 15 - 9);
            format!("uint {w:#x} (as rgb9e5 {:?})", [w & 0x1ff, (w >> 9) & 0x1ff, (w >> 18) & 0x1ff].map(|m| m as f32 * e))
        }
        49 => format!("unorm8x2 {:?}", unorm8(2)),
        54 => format!("half {}", half(u16_at(0))),
        56 => format!("unorm16 {}", f32::from(u16_at(0)) / 65535.0),
        57 => format!("uint16 {}", u16_at(0)),
        61 | 65 => format!("unorm8 {}", f32::from(b.first().copied().unwrap_or(0)) / 255.0),
        67 => {
            let w = u32_at(0);
            let e = 2f32.powi((w >> 27) as i32 - 15 - 9);
            format!("rgb9e5 {:?}", [w & 0x1ff, (w >> 9) & 0x1ff, (w >> 18) & 0x1ff].map(|m| m as f32 * e))
        }
        _ => format!("bytes {:02x?}", b),
    }
}

/// [`pixel_trace`]'s line for a target dumped (`i`, `resource`, its writers)
/// whose rows (`pitch` apart, `width` by `height`, `format`) were read back.
#[allow(clippy::too_many_arguments)]
fn pixel_line(frame: u64, i: usize, resource: crate::object::This, format: u32, width: u32, height: u32, pitch: usize, rows: &[u8]) {
    let pixels = trace_pixels(frame);
    if pixels.is_empty() {
        return;
    }
    let (sw, sh) = output_size().unwrap_or((width, height));
    let writers = LAST_WRITERS.with(|l| l.borrow().clone());
    let address = crate::resource::memory_of(resource).map_or_else(|| "none".to_owned(), |a| format!("{a:#x}"));
    // Screen-shaped: the output's aspect (within a texel's rounding) at its
    // size or smaller. Probe atlases and the like are said as such, with no
    // texel: a scaled one would mean nothing there.
    let (w, h, sw64, sh64) = (u64::from(width), u64::from(height), u64::from(sw.max(1)), u64::from(sh.max(1)));
    let shaped = w <= sw64 && (w * sh64).abs_diff(h * sw64) <= sw64.max(sh64);
    if !shaped {
        tracing::info!(
            frame,
            i,
            ?resource,
            address = %address,
            format,
            size = format_args!("{width}x{height}"),
            %writers,
            "pixel trace: a target dumped that is not screen-shaped: no texel (MUD_PIXEL_TRACE)"
        );
        return;
    }
    let bytes = match format {
        2 | 3 => 16,
        10 | 11 | 16 => 8,
        49 => 2,
        60..=65 => 1,
        _ => texel_bytes(format).unwrap_or(4),
    };
    let texel_at = |tx: usize, ty: usize| rows.get(ty * pitch + tx * bytes..ty * pitch + (tx + 1) * bytes);
    // Its raw words (an index or a flag of 0xffffffff reads as NaN in a
    // float view).
    let words = |t: &[u8]| -> String {
        if t.len() >= 4 {
            let w: Vec<String> = t.chunks_exact(4).map(|c| format!("{:08x}", u32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect();
            w.join(" ")
        } else {
            t.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
        }
    };
    for (x, y, what) in pixels {
        let tx = (u64::from(x) * w / sw64).min(w.saturating_sub(1)) as usize;
        let ty = (u64::from(y) * h / sh64).min(h.saturating_sub(1)) as usize;
        let Some(texel) = texel_at(tx, ty) else { continue };
        // A target at half the output's size or less: the 3x3 texels
        // around, raw (an edge or a downsample may miss one texel).
        let around = if sw64 >= 2 * w {
            let mut cells = Vec::new();
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (cx, cy) = (tx as i64 + dx, ty as i64 + dy);
                    let cell = (cx >= 0 && cy >= 0 && (cx as u64) < w && (cy as u64) < h)
                        .then(|| texel_at(cx as usize, cy as usize))
                        .flatten()
                        .map_or_else(|| "-".to_owned(), words);
                    cells.push(cell);
                }
            }
            cells.join(" | ")
        } else {
            String::new()
        };
        tracing::info!(
            frame,
            pixel = format_args!("{x},{y}"),
            what,
            i,
            ?resource,
            address = %address,
            format,
            size = format_args!("{width}x{height}"),
            texel = format_args!("{tx},{ty}"),
            value = %decode_texel(format, texel),
            raw = %words(texel),
            around_3x3 = %around,
            %writers,
            "pixel trace: the texel of a target dumped at the pixel asked for (MUD_PIXEL_TRACE)"
        );
    }
}

fn half(h: u16) -> f32 {
    let (sign, exp, man) = ((h >> 15) as u32, ((h >> 10) & 0x1f) as i32, (h & 0x3ff) as f32);
    let v = match exp {
        0 => man * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    };
    if sign == 1 { -v } else { v }
}

/// A float packed in `bits` with a 5-bit exponent and `man` mantissa bits
/// (the 11- and 10-bit floats of R11G11B10).
fn small_float(bits: u32, man: u32) -> f32 {
    let (exp, m) = ((bits >> man) & 0x1f, (bits & ((1 << man) - 1)) as f32);
    match exp {
        0 => m / (1 << man) as f32 * 2f32.powi(-14),
        31 => f32::INFINITY,
        e => (1.0 + m / (1 << man) as f32) * 2f32.powi(e as i32 - 15),
    }
}

/// Converts host-format rows to opaque 8-bit RGBA for the RGB dump. Byte
/// colors and packed 16-bit BGR use their full channel range. Other formats
/// scale to the highest finite value, with single channels shown in grey
/// from their lowest to highest value. Returns `None` for unhandled formats.
fn to_rgba(format: u32, w: usize, h: usize, pitch: usize, rows: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h * 4);
    let px = |x: usize, y: usize, n: usize| &rows[y * pitch + x * n..][..n];
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap_or([0; 4]));
    // Channel values as floats, then scaled.
    type Decode = Box<dyn Fn(&[u8]) -> [f32; 3]>;
    let (n, decode): (usize, Decode) = match format {
        27..=32 => {
            for y in 0..h {
                for x in 0..w {
                    let p = px(x, y, 4);
                    out.extend([p[0], p[1], p[2], 255]);
                }
            }
            return Some(out);
        }
        // B8G8R8A8 and B8G8R8X8 (89 is R10G10B10_XR_BIAS_A2, below).
        87 | 88 | 90..=93 => {
            for y in 0..h {
                for x in 0..w {
                    let p = px(x, y, 4);
                    out.extend([p[2], p[1], p[0], 255]);
                }
            }
            return Some(out);
        }
        // B5G6R5, B5G5R5A1 and B4G4R4A4 store blue in the low bits.
        85 | 86 | 115 => {
            let (rb_bits, green_bits) = match format {
                85 => (5, 6),
                86 => (5, 5),
                _ => (4, 4),
            };
            let unorm8 = |value: u16, bits: u32| {
                let max = (1u16 << bits) - 1;
                (((value & max) * 255 + max / 2) / max) as u8
            };
            for y in 0..h {
                for x in 0..w {
                    let word = u16_at(px(x, y, 2), 0);
                    out.extend([
                        unorm8(word >> (rb_bits + green_bits), rb_bits),
                        unorm8(word >> rb_bits, green_bits),
                        unorm8(word, rb_bits),
                        255,
                    ]);
                }
            }
            return Some(out);
        }
        23..=25 | 89 => (4, Box::new(move |b| {
            let v = u32_at(b, 0);
            [(v & 0x3ff) as f32, (v >> 10 & 0x3ff) as f32, (v >> 20 & 0x3ff) as f32]
        })),
        26 => (4, Box::new(move |b| {
            let v = u32_at(b, 0);
            [small_float(v & 0x7ff, 6), small_float(v >> 11 & 0x7ff, 6), small_float(v >> 22, 5)]
        })),
        9..=10 => (8, Box::new(move |b| [half(u16_at(b, 0)), half(u16_at(b, 1)), half(u16_at(b, 2))])),
        11..=14 => (8, Box::new(move |b| [0, 1, 2].map(|i| f32::from(u16_at(b, i))))),
        33..=34 => (4, Box::new(move |b| [half(u16_at(b, 0)), half(u16_at(b, 1)), 0.0])),
        1..=2 => (16, Box::new(move |b| {
            [0, 1, 2].map(|i| f32::from_bits(u32_at(b, i)))
        })),
        15..=16 => (8, Box::new(move |b| [f32::from_bits(u32_at(b, 0)), f32::from_bits(u32_at(b, 1)), 0.0])),
        35..=38 => (4, Box::new(move |b| [f32::from(u16_at(b, 0)), f32::from(u16_at(b, 1)), 0.0])),
        48..=52 => (2, Box::new(move |b| [f32::from(b[0]), f32::from(b[1]), 0.0])),
        // Single channels (and depth planes): shown as grey.
        39..=43 => (4, Box::new(move |b| [f32::from_bits(u32_at(b, 0)); 3])),
        19..=22 => (8, Box::new(move |b| [f32::from_bits(u32_at(b, 0)); 3])),
        44..=47 => (4, Box::new(move |b| [(u32_at(b, 0) & 0xff_ffff) as f32; 3])),
        53..=54 => (2, Box::new(move |b| [half(u16_at(b, 0)); 3])),
        55..=59 => (2, Box::new(move |b| [f32::from(u16_at(b, 0)); 3])),
        60..=65 => (1, Box::new(move |b| [f32::from(b[0]); 3])),
        _ => return None,
    };
    let values: Vec<[f32; 3]> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| decode(px(x, y, n)))
        .collect();
    let grey = matches!(format, 19..=22 | 39..=47 | 53..=65);
    let finite = values.iter().flatten().copied().filter(|v| v.is_finite());
    let (low, high) = if grey {
        finite.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)))
    } else {
        (0.0, finite.fold(0.0f32, f32::max))
    };
    let range = (high - low).max(1e-20);
    // How much of the target holds anything: a lit scene and one bright
    // lamp on black have the same highest value.
    let above = values.iter().filter(|v| v.iter().any(|c| c.is_finite() && *c > low)).count();
    let nonzero_percent = above as f32 * 100.0 / values.len().max(1) as f32;
    tracing::info!(format, low, high, nonzero_percent, "target values");
    // Small float colour targets (the 1x1 luminance and exposure targets):
    // every texel's four channels as numbers. The picture has no alpha and
    // eight bits a channel.
    if matches!(format, 1..=2 | 9..=10) && w * h <= 16 {
        for y in 0..h {
            for x in 0..w {
                let b = px(x, y, n);
                let texel: [f32; 4] = if n == 16 {
                    [0, 1, 2, 3].map(|i| f32::from_bits(u32_at(b, i)))
                } else {
                    [0, 1, 2, 3].map(|i| half(u16_at(b, i)))
                };
                tracing::info!(format, x, y, ?texel, "target texel");
            }
        }
    }
    // R32_UINT targets hold packed light (the title reads them back as
    // R9G9B9E5): as floats their low, high and share above the lowest say
    // nothing. How many texels hold any bit, and the highest channel value
    // of the packed reading.
    if format == 42 {
        let (mut set, mut packed_high) = (0usize, 0f32);
        for y in 0..h {
            for x in 0..w {
                let v = u32_at(px(x, y, 4), 0);
                set += usize::from(v != 0);
                let scale = 2f32.powi((v >> 27) as i32 - 24);
                for k in 0..3 {
                    packed_high = packed_high.max((v >> (9 * k) & 0x1ff) as f32 * scale);
                }
            }
        }
        let nonzero_bits_percent = set as f32 * 100.0 / (w * h).max(1) as f32;
        tracing::info!(format, nonzero_bits_percent, packed_high, "target values as packed light");
        // The same words as plain numbers, by class. Tables of indices and
        // masks say nothing as floats or as packed light: in the title's
        // shadow-mask table 0 is a block in full shadow, a word up to 255
        // one value for the block, above that a block of the atlas, and all
        // ones a texel never written.
        let mut classes = [0usize; 6];
        let mut highest_below_ones = 0u32;
        for y in 0..h {
            for x in 0..w {
                let v = u32_at(px(x, y, 4), 0);
                classes[match v {
                    0 => 0,
                    1..=15 => 1,
                    16..=255 => 2,
                    256..=0x00ff_ffff => 3,
                    u32::MAX => 5,
                    _ => 4,
                }] += 1;
                if v != u32::MAX {
                    highest_below_ones = highest_below_ones.max(v);
                }
            }
        }
        tracing::info!(
            format,
            width = w,
            height = h,
            zero = classes[0],
            one_to_15 = classes[1],
            to_255 = classes[2],
            to_24_bits = classes[3],
            larger = classes[4],
            all_ones = classes[5],
            highest_below_ones,
            "target values as words"
        );
    }
    // Float colours (scene light) go through a cube root: scaled linearly,
    // a night scene under one lamp of 50 units came out all black.
    let curved = matches!(format, 1..=2 | 9..=10 | 26);
    for v in values {
        let c = v.map(|c| {
            let t = ((c - low) / range).clamp(0.0, 1.0);
            ((if curved { t.cbrt() } else { t }) * 255.0) as u8
        });
        out.extend([c[0], c[1], c[2], 255]);
    }
    Some(out)
}

/// Pixels per side of the grid [`probe`] reads.
const GRID: u32 = 4;
/// Bytes between the grid's pixels in the readback buffer (placement
/// alignment).
const SLOT: u64 = 512;

/// Records copies of a grid of pixels of `texture` (8-bit color, in the
/// copy-source state) into a readback buffer, to tell black frames.
pub(crate) fn probe(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<ID3D12Resource> {
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if !matches!(d.Format.0, 27..=29 | 87 | 90 | 91) {
        return None;
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: SLOT * u64::from(GRID * GRID),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; an open list; locations naming live resources.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        for i in 0..GRID * GRID {
            let (x, y) = (
                (2 * (i % GRID) + 1) * d.Width as u32 / (2 * GRID),
                (2 * (i / GRID) + 1) * d.Height / (2 * GRID),
            );
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: SLOT * u64::from(i),
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: d.Format,
                            Width: 1,
                            Height: 1,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let pixel = D3D12_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + 1,
                bottom: y + 1,
                back: 1,
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&pixel));
        }
        Some(buffer)
    }
}

/// Whether every pixel [`probe`] read is (near) black.
pub(crate) fn black(buffer: &ID3D12Resource) -> bool {
    let mut data = std::ptr::null_mut();
    // SAFETY: the copies finished (every submission is waited for).
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return false;
        }
        let bytes =
            std::slice::from_raw_parts(data.cast::<u8>(), (SLOT * u64::from(GRID * GRID)) as usize);
        let level = bytes
            .chunks(SLOT as usize)
            .flat_map(|pixel| pixel[..3].iter().copied())
            .max()
            .unwrap_or(0);
        buffer.Unmap(0, None);
        let mut levels = LEVELS.lock().unwrap_or_else(|e| e.into_inner());
        if levels.len() == 12 {
            levels.pop_front();
        }
        levels.push_back(level);
        level < 8
    }
}

/// The brightest probed channel of the last frames, oldest first: a fade
/// darkens over several, a glitch drops at once.
static LEVELS: std::sync::Mutex<std::collections::VecDeque<u8>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub(crate) fn recent_levels() -> Vec<u8> {
    let levels = LEVELS.lock().unwrap_or_else(|e| e.into_inner());
    levels.iter().copied().collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_buffer_is_told_against_title_memory_word_by_word() {
        let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let ours = words(&[0, 7, 0, 0xffff_ffff]);
        let title = words(&[0, 9, 5, 0xffff_ffff]);
        assert_eq!(super::against_title(&ours, &title), (2, 1, Some((4, 7, 9))));
        assert_eq!(super::against_title(&ours, &ours), (0, 2, None));
        assert_eq!(super::words_hex(&words(&[1, 0xdead_beef])), "00000001 deadbeef");
    }

    #[test]
    fn crc_matches_the_png_check_value() {
        assert_eq!(crate::png::crc32(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn packed_bgr_targets_preserve_color_and_skip_row_padding() {
        // Each 2x2 target has red, green, blue and a mixed color. The first
        // row has a padding word, and alpha bits do not affect the RGB dump.
        for (format, words, mixed) in [
            (85, [0xf800u16, 0x07e0, 0x001f, 0x8408], [132, 130, 66, 255]),
            (86, [0x7c00, 0x03e0, 0x801f, 0xc208], [132, 132, 66, 255]),
            (115, [0x0f00, 0x00f0, 0xf00f, 0xf841], [136, 68, 17, 255]),
        ] {
            let [red, green, blue, blend] = words;
            let rows = [red, green, 0xcafe, blue, blend]
                .map(u16::to_le_bytes)
                .concat();
            let expected = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], mixed].concat();
            assert_eq!(
                super::to_rgba(format, 2, 2, 6, &rows),
                Some(expected),
                "format {format}"
            );
        }
    }

    /// `MUD_DUMP_AT`: seconds and frames read, the window counted from its
    /// first frame.
    #[test]
    fn entry_watch_tokens_read_tables_entries_and_dwords() {
        let w = super::parse_entry_watch("IrradianceCache_Shade@880,220/8/c,u5.1e0/c0/c4|sr_tracing:CS_RayMiss@c40");
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].0, "irradiancecache_shade");
        assert_eq!(w[0].2[0], super::EntryToken { user_data: None, entry: 0x880, dwords: vec![] });
        assert_eq!(w[0].2[1], super::EntryToken { user_data: None, entry: 0x220, dwords: vec![8, 0xc] });
        assert_eq!(w[0].2[2], super::EntryToken { user_data: Some(5), entry: 0x1e0, dwords: vec![0xc0, 0xc4] });
        assert_eq!((w[1].0.as_str(), w[1].1.as_deref()), ("cs_raymiss", Some("sr_tracing")));
    }

    #[test]
    fn float_censuses_tell_nan_infinity_zero_and_negative() {
        // 32-bit: a NaN, an infinity, a zero, a negative one.
        let words: Vec<u8> = [0x7FC0_0000u32, 0x7F80_0000, 0, 0xBF80_0000].iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(super::float_census(41, 4, 1, 16, &words), Some([4, 1, 1, 1, 1]));
        assert_eq!(super::word_census(&words), [4, 1, 1, 1]);
        // 16-bit: a NaN (0x7E00), one (0x3C00).
        let halves: Vec<u8> = [0x7E00u16, 0x3C00].iter().flat_map(|h| h.to_le_bytes()).collect();
        assert_eq!(super::float_census(54, 2, 1, 4, &halves), Some([2, 1, 0, 0, 0]));
        // R11G11B10: all zeros, then red a NaN (exponent 31, mantissa 1).
        let packed: Vec<u8> = [0u32, (31 << 6) | 1].iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(super::float_census(26, 2, 1, 8, &packed), Some([2, 1, 0, 1, 0]));
        assert_eq!(super::float_census(28, 1, 1, 4, &[0; 4]), None);
        // A NaN in the last column of the second row.
        let mut grid = vec![0u8; 2 * 2 * 4];
        grid[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(super::nan_where(41, 2, 2, 8, &grid).as_deref(), Some("x 1..=1, y 1..=1; most in column 1 (1), in row 1 (1)"));
        // Values: one in half and in R11G11B10's red (exponent 15, mantissa 0).
        assert_eq!(super::float_value(0x3C00, 5, 10, true), Some(1.0));
        assert_eq!(super::float_value(15 << 6, 5, 6, false), Some(1.0));
        assert_eq!(super::float_value(0x7E00, 5, 10, true), None);
        let ones: Vec<u8> = [0x3C00u16, 0x3C00, 0x3C00, 0x3C00].iter().flat_map(|h| h.to_le_bytes()).collect();
        assert_eq!(super::float_levels(10, 1, 1, 8, &ones).map(|l| l[3]), Some(1.0));
        // R9G9B9E5: mantissas 256 with exponent 16 are 1.0 each.
        let one = ((16u32 << 27) | (256 << 18) | (256 << 9) | 256).to_le_bytes();
        assert!(super::float_levels(67, 1, 1, 4, &one).is_some_and(|l| (l[3] - 1.0).abs() < 1e-6));
    }

    #[test]
    fn dump_at_reads_seconds_and_frames_and_counts_its_window() {
        assert_eq!(super::parse_dump_at("10"), Some((10.0, 6)));
        assert_eq!(super::parse_dump_at(" 2.5 , 3 "), Some((2.5, 3)));
        assert_eq!(super::parse_dump_at("5,0"), Some((5.0, 1)));
        assert_eq!(super::parse_dump_at("-1"), None);
        assert_eq!(super::parse_dump_at("soon"), None);
        assert!(!super::in_window(99, 100, 3));
        assert!(super::in_window(100, 100, 3) && super::in_window(102, 100, 3));
        assert!(!super::in_window(103, 100, 3));
        assert!(!super::in_window(100, u64::MAX, 3));
    }

    /// Block means, and the share of blocks changed between two grids.
    #[test]
    fn block_means_and_changes_find_a_region_that_flips() {
        // 128 bytes a row, 32 rows: 2 x 2 blocks; the top-left one 200.
        let mut rows = vec![10u8; 128 * 32];
        for y in 0..16 {
            rows[y * 128..y * 128 + 64].fill(200);
        }
        let a = super::block_means(&rows, 128, 32);
        assert_eq!(a, vec![200, 10, 10, 10]);
        let b = super::block_means(&vec![10u8; 128 * 32], 128, 32);
        assert_eq!(super::changed_percent(&a, &b), 25.0);
        assert_eq!(super::changed_percent(&a, &a), 0.0);
        assert_eq!(super::changed_percent(&a, &[1, 2]), 0.0);
    }

    /// R16G16B16A16_UNORM is integers, not half floats; 89 is 10:10:10:2,
    /// not B8G8R8A8.
    #[test]
    fn unorm16_and_xr_bias_targets_decode_as_their_formats() {
        // Red 0x8000 (a half-float -0), green 0x4000, blue 0.
        let unorm16 = [0x00, 0x80, 0x00, 0x40, 0, 0, 0xff, 0xff];
        assert_eq!(super::to_rgba(11, 1, 1, 8, &unorm16), Some(vec![255, 127, 0, 255]));
        // Red 0x3ff, green 0x1ff, blue 0, alpha 3.
        let xr = (0x3ffu32 | 0x1ff << 10 | 3 << 30).to_le_bytes();
        assert_eq!(super::to_rgba(89, 1, 1, 4, &xr), Some(vec![255, 127, 0, 255]));
        // B8G8R8A8 still swaps to RGBA.
        assert_eq!(super::to_rgba(87, 1, 1, 4, &[1, 2, 3, 4]), Some(vec![3, 2, 1, 255]));
    }

    /// `MUD_PIXEL_TRACE`: pixels split by '/', `auto`, the frame.
    #[test]
    fn pixel_trace_takes_several_pixels_and_auto() {
        let ask = super::parse_trace("640,900/auto/1900, 1000,77").unwrap();
        assert_eq!(ask.given, vec![(640, 900), (1900, 1000)]);
        assert!(ask.auto);
        assert_eq!(ask.frame, Some(77));
        let ask = super::parse_trace("auto").unwrap();
        assert!(ask.auto && ask.given.is_empty() && ask.frame.is_none());
        assert_eq!(super::parse_trace("12,34").unwrap().given, vec![(12, 34)]);
        assert!(super::parse_trace("").is_none());
        assert!(super::parse_trace("x,y").is_none());
    }

    /// `MUD_PIXEL_TRACE=auto`: the 3 darkest of the lower 60%, 100 output
    /// pixels apart, and a lit one; the upper 40% is not looked at.
    #[test]
    fn auto_picks_dark_pixels_apart_and_a_lit_one() {
        // A 400x200 picture shown at 800x400: bright, with a black top row
        // (above the lower 60%), and dark spots at (10, 150), (12, 150)
        // (too near) and (300, 190), the darkest first.
        let luma = |x: u32, y: u32| match (x, y) {
            (_, 0) => 0.0,
            (10, 150) => 0.001,
            (12, 150) => 0.002,
            (300, 190) => 0.003,
            _ => 0.5 + x as f32 / 1000.0,
        };
        let picks = super::pick_pixels(400, 200, (800, 400), luma);
        let said: Vec<(u32, u32, &str)> = picks.iter().map(|&(x, y, what, _)| (x, y, what)).collect();
        assert_eq!(said.len(), 4);
        assert_eq!(said[0], (21, 301, "dark1"));
        assert_eq!(said[1], (601, 381, "dark2"));
        assert_eq!(said[2].2, "dark3");
        assert!(said[2].0.abs_diff(21) >= 100 || said[2].1.abs_diff(301) >= 100);
        assert_eq!(said[3].2, "lit");
        assert!(picks[3].3 > 0.8);
        // Not finite shows black: counted as 0.
        let picks = super::pick_pixels(4, 10, (4, 10), |x, y| if (x, y) == (1, 9) { f32::NAN } else { 1.0 });
        assert_eq!((picks[0].0, picks[0].1, picks[0].3), (1, 9, 0.0));
    }
}
