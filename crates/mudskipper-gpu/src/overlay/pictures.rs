//! F2's pictures: while F2's recording runs (`super::record`) and the F1
//! Overlay switch Pictures with F2 is on (`MUD_REC_PICTURES=1`; live, off),
//! the picture the upscaler is given (the colour it takes in, at the render
//! size: before the upscaling and before the game's UI) is copied where the
//! upscaler is recorded, read back once its list has run on the card, made
//! 8-bit RGB and kept in memory: one upscaling in `MUD_REC_PICTURES_EVERY`
//! (1), the last `MUD_REC_PICTURES_GB` (4) of them, fewer if the PC's memory
//! runs short. Nothing is compressed or written until F2 stops, so the frame
//! times move little. Then they go beside the recording, into a folder of
//! its name ending `-pictures`: a PNG each, named by its frame's line in the
//! recording (`02-53-19.695_f000123.png` for `02:53:19.695 +00:02.9  frame
//! 123 ...`), `pictures.csv`, and `flipbook.html`, which steps through them
//! with the recording's lines of their frames beside them.
//!
//! A picture is the frame's that is shown first after its list went to the
//! card (the last sent before it, as frame generation's prepare pass is).
//! What the upscaler is given is light as it is (floats): it is made 8-bit
//! with one exposure for the whole recording, measured on the first picture
//! that is not black (`MUD_REC_PICTURES_EXPOSURE`: so many stops more, or
//! fewer; `each`: each picture measured on itself), through ACES's filmic
//! curve, so that the pictures compare with each other; it is not the game's
//! own tone curve. A texel that is no number or infinite is drawn magenta,
//! and counted.
//!
//! While frame generation makes frames (`MUD_REC_PICTURES_BETWEEN`, on; `0`
//! or `off`: the upscaler's pictures as without frame generation), the
//! pictures are instead the frames shown, in the order they are shown: each
//! in-between frame and the real frame after it, as presented (the output
//! size, with the game's UI), copied on the list FFX hands frame generation's
//! callback (`crate::framegen`), at half the size each way (2 x 2 texels
//! averaged; the memory holds four times as many). An in-between frame has a
//! cyan square edged black in its bottom-right corner, and its name ends
//! `_between` (`_real` the real frame's); FSR's own in-between frames (frames
//! without the game's motion) are not taken. FFX's list runs on its own
//! queue, with no fence of ours: a copy is read back once frame generation
//! has been called [`SHOWN_RUN`] times more.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::{Mutex, MutexGuard, OnceLock, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::object::This;

/// Copies taken and not yet read back or let go, at most; one more is missed.
const OUT_AT_MOST: u64 = 12;
/// The same for the frames shown, which wait [`SHOWN_RUN`] calls (two copies
/// a call, or more).
const OUT_SHOWN_AT_MOST: u64 = 20;
/// Frame generation's calls after a copy on FFX's list by which that list
/// has surely run (FFX's swap chain takes no more presents than it has
/// buffers before the earlier ones have gone).
const SHOWN_RUN: u64 = 6;
/// For a few more seconds than this after frame generation's last call, the
/// frames shown are taken, not the upscaler's pictures.
const GENERATING_MS: u64 = 1000;
/// Read-back buffers kept, at most, for use again.
const FREE_AT_MOST: usize = 24;
/// Lists holding a copy not yet sent to the card, at most (past it the
/// oldest is let go: a list not sent the usual way).
const ON_LISTS_AT_MOST: usize = 16;
/// How long a picture's list may take to run before the picture is let go.
const RUN_AT_MOST: Duration = Duration::from_secs(5);
/// A texel that is no number or infinite.
const ODD: [u8; 3] = [255, 0, 255];
/// Where the exposure puts the mean of a picture's light (by its logarithm).
const MID_GREY: f32 = 0.18;
/// The recording's lines the flipbook holds before the first picture's frame
/// and after the last one's.
const AROUND: usize = 6;

/// F2's recording runs: pictures are taken while the switch is on.
static TAKING: AtomicBool = AtomicBool::new(false);
/// The upscalings while taking (for one in every so many).
static CALLS: AtomicU64 = AtomicU64::new(0);
/// Copies taken and not yet read back or let go.
static OUT: AtomicU64 = AtomicU64::new(0);
/// Of the recording: copies taken, pictures missed and kept.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static MISSED: AtomicU64 = AtomicU64::new(0);
static KEPT: AtomicUsize = AtomicUsize::new(0);
/// Bytes of the pictures kept in memory now ([`kept_bytes`]).
static KEPT_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Bytes of the pictures kept in memory now, until F2 stops and they are
/// saved: up to `MUD_REC_PICTURES_GB` (4) of the process's memory (Rust's big
/// blocks), which the RAM line (`crate::ram`) tells apart, as a tool's and
/// not the game's.
pub(crate) fn kept_bytes() -> u64 {
    KEPT_BYTES.load(Relaxed) as u64
}
/// Saving, how many saved of how many; when the last saving ended
/// (`now_ms`) and whether all of it was saved.
static SAVING: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicUsize = AtomicUsize::new(0);
static TO_SAVE: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
static WHOLE: AtomicBool = AtomicBool::new(false);
/// Some list holds a copy not yet sent.
static PENDING: AtomicBool = AtomicBool::new(false);
/// Frame generation's calls, ever, and when the last was (`now_ms`).
static GENERATED: AtomicU64 = AtomicU64::new(0);
static GENERATED_AT: AtomicU64 = AtomicU64::new(0);
/// Of the recording: frame generation's calls while taking (for one in every
/// so many, and the pictures' numbers).
static SHOWN_CALLS: AtomicU64 = AtomicU64::new(0);
/// The recording's last frame line: its frame, clock, seconds since the
/// start and when it came (the frames shown are named by it); and the
/// seconds since the start of the last call the frames shown were taken of.
static LAST_LINE: Mutex<Option<(u64, [u16; 7], f64, Instant)>> = Mutex::new(None);
static LAST_CALL: Mutex<f64> = Mutex::new(0.0);
/// Read-back buffers of copies on FFX's list given up on before it surely
/// ran: kept till the next recording begins.
static GRAVE: Mutex<Vec<Taken>> = Mutex::new(Vec::new());

/// A picture's copy on its way back: a read-back buffer and where in it.
struct Taken {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

/// Read-back buffers not in use.
static FREE: Mutex<Vec<Taken>> = Mutex::new(Vec::new());
/// Copies on lists not yet sent to the card, by list (`HostList::id`),
/// oldest first.
static ON_LIST: Mutex<Vec<(usize, Taken)>> = Mutex::new(Vec::new());
/// Copies whose lists went to the card since the last frame was shown.
static SENT: Mutex<Vec<Taken>> = Mutex::new(Vec::new());
/// The recording's file, while it runs.
static LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn number(name: &str, otherwise: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(otherwise)
}

/// One upscaling in so many is kept (`MUD_REC_PICTURES_EVERY`, 1).
fn every() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| number("MUD_REC_PICTURES_EVERY", 1))
}

/// While frame generation makes frames, the frames shown are taken
/// (`MUD_REC_PICTURES_BETWEEN`; on, `0` or `off`: the upscaler's pictures).
fn between_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_REC_PICTURES_BETWEEN").map_or(true, |v| !matches!(v.trim(), "0" | "off")))
}

/// Whether frame generation was called lately (its frames are taken then).
fn generating() -> bool {
    let at = GENERATED_AT.load(Relaxed);
    at != 0 && crate::host::now_ms().saturating_sub(at) < GENERATING_MS
}

/// The memory the pictures are kept in, GB (`MUD_REC_PICTURES_GB`, 4).
fn gb() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| number("MUD_REC_PICTURES_GB", 4))
}

/// `MUD_REC_PICTURES_EXPOSURE`: stops more (fewer, below 0) than measured;
/// and whether each picture is measured on itself (`each`).
fn exposure_asked(value: Option<&str>) -> (f32, bool) {
    let value = value.map_or("", str::trim);
    if value.eq_ignore_ascii_case("each") {
        return (0.0, true);
    }
    let stops = value.parse::<f32>().ok().filter(|s| s.is_finite()).map_or(0.0, |s| s.clamp(-16.0, 16.0));
    (stops, false)
}

/// Beside the recording `log`: a folder of its name ending `-pictures`.
fn folder_of(log: &Path) -> PathBuf {
    let stem = log.file_stem().map_or_else(|| "recording".into(), |s| s.to_string_lossy());
    log.with_file_name(format!("{stem}-pictures"))
}

/// F2's recording into `log` began: pictures are taken while the switch is
/// on. The line for the recording's head, with the switch on.
pub(crate) fn begin(log: &Path) -> Option<String> {
    // (Copies of a recording before, still on lists, are not this one's.)
    clear();
    CALLS.store(0, Relaxed);
    SHOWN_CALLS.store(0, Relaxed);
    *lock(&LAST_LINE) = None;
    *lock(&LAST_CALL) = 0.0;
    lock(&GRAVE).clear();
    TAKEN.store(0, Relaxed);
    MISSED.store(0, Relaxed);
    KEPT.store(0, Relaxed);
    *lock(&LOG) = Some(log.to_path_buf());
    TAKING.store(true, Relaxed);
    crate::live::REC_PICTURES.get().then(|| {
        format!(
            "PICTURES on (F1 Pictures with F2): the picture the upscaler is given{}, one upscaling in {}, the last {} GB kept in memory, saved when F2 stops into {}: a PNG each named by its frame's line (clock, frame), pictures.csv and flipbook.html",
            if between_on() {
                "; while frame generation makes frames, the frames shown instead (each in-between frame, with a cyan square bottom right, and the real frame after it; at half the size each way; MUD_REC_PICTURES_BETWEEN)"
            } else {
                ""
            },
            every(),
            gb(),
            folder_of(log).display()
        )
    })
}

/// F2's recording stopped: no more pictures are taken. The line for it, if
/// any were taken or the switch is on.
pub(crate) fn end() -> Option<String> {
    TAKING.store(false, Relaxed);
    clear();
    let taken = TAKEN.load(Relaxed);
    if taken == 0 {
        return crate::live::REC_PICTURES.get().then(|| {
            "PICTURES none taken: the upscaler did not run, or what it is given is of a format they do not know".to_owned()
        });
    }
    let folder = lock(&LOG).as_deref().map(folder_of).unwrap_or_default();
    Some(format!(
        "PICTURES {taken} taken, {} missed so far (the card behind, or the last ones on their way back); the last {} GB of them are being saved to {} (the corner says how far)",
        MISSED.load(Relaxed),
        gb(),
        folder.display()
    ))
}

/// After the recording's last line is on disk: the pictures kept go to their
/// folder, on the pictures' thread.
pub(crate) fn save() {
    let Some(log) = lock(&LOG).take() else { return };
    if TAKEN.load(Relaxed) == 0 {
        return;
    }
    SAVED.store(0, Relaxed);
    TO_SAVE.store(0, Relaxed);
    SAVING.store(true, Relaxed);
    if !tell(Told::Save(log)) {
        SAVING.store(false, Relaxed);
    }
}

/// For the corner: the pictures kept while F2 records with the switch on,
/// the saving after, and for a few seconds how it ended.
pub(crate) fn corner() -> Option<String> {
    if SAVING.load(Relaxed) {
        return Some(format!("saving pictures {} %", SAVED.load(Relaxed) * 100 / TO_SAVE.load(Relaxed).max(1)));
    }
    if TAKING.load(Relaxed) && crate::live::REC_PICTURES.get() {
        return Some(format!("pictures {}", KEPT.load(Relaxed)));
    }
    let done = DONE.load(Relaxed);
    let shown = done != 0 && crate::host::now_ms() < done + 4000;
    shown.then(|| if WHOLE.load(Relaxed) { "pictures saved" } else { "pictures NOT all saved" }.to_owned())
}

/// Lets go of `n` copies (their lists hold them till they have run);
/// `missed`: pictures lost.
fn gone(n: usize, missed: bool) {
    if n > 0 {
        OUT.fetch_sub(n as u64, Relaxed);
        if missed {
            MISSED.fetch_add(n as u64, Relaxed);
        }
    }
}

/// Lets go of the copies on lists and sent.
fn clear() {
    let mut on_list = lock(&ON_LIST);
    let n = on_list.len() + std::mem::take(&mut *lock(&SENT)).len();
    on_list.clear();
    PENDING.store(false, Release);
    drop(on_list);
    gone(n, false);
}

/// How the bytes of a texel are read.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pixel {
    F32,
    F16,
    R11G11B10,
    Rgb9E5,
    Rgb10A2,
    Rgba8,
    Bgra8,
}

impl Pixel {
    fn bytes(self) -> usize {
        match self {
            Pixel::F32 => 16,
            Pixel::F16 => 8,
            _ => 4,
        }
    }

    /// Light as it is (floats), not ready to show.
    fn float(self) -> bool {
        matches!(self, Pixel::F32 | Pixel::F16 | Pixel::R11G11B10 | Pixel::Rgb9E5)
    }
}

/// The formats a picture is taken of (DXGI's numbers; the typeless ones as
/// their float or unsigned normalized kin).
fn pixel(format: i32) -> Option<Pixel> {
    Some(match format {
        1 | 2 => Pixel::F32,
        9 | 10 => Pixel::F16,
        26 => Pixel::R11G11B10,
        67 => Pixel::Rgb9E5,
        23 | 24 => Pixel::Rgb10A2,
        27..=29 => Pixel::Rgba8,
        87 | 88 | 90..=93 => Pixel::Bgra8,
        _ => return None,
    })
}

/// Whether a read-back buffer of `footprint` holds a picture of `size` of
/// `format`.
fn fits(footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT, size: [u32; 2], format: i32) -> bool {
    let f = &footprint.Footprint;
    [f.Width, f.Height] == size && f.Format.0 == format
}

/// A read-back buffer for `size` of a texture like `desc`'s.
fn made(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, size: [u32; 2]) -> Option<Taken> {
    let mut of = *desc;
    (of.Width, of.Height, of.MipLevels, of.DepthOrArraySize) = (u64::from(size[0]), size[1], 1, 1);
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: a plain query; outputs for one subresource.
    unsafe { device.GetCopyableFootprints(&of, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total)) };
    if total == 0 || total == u64::MAX {
        return None;
    }
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &buffer_desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
            .ok()?;
    }
    Some(Taken { buffer: buffer?, footprint })
}

/// A read-back buffer not in use for `size` of `format`, if one is.
fn free_one(size: [u32; 2], format: i32) -> Option<Taken> {
    let mut free = lock(&FREE);
    let at = free.iter().rposition(|t| fits(&t.footprint, size, format))?;
    Some(free.swap_remove(at))
}

/// A read-back buffer read, for use again (past [`FREE_AT_MOST`], the
/// oldest goes).
fn freed(taken: Taken) {
    let mut free = lock(&FREE);
    free.push(taken);
    if free.len() > FREE_AT_MOST {
        free.remove(0);
    }
}

/// Puts `copy` on list `id`, in place of one already there (the list made
/// again before it was sent); past `most` lists the oldest's goes. What was
/// put out.
fn put<T>(on_list: &mut Vec<(usize, T)>, id: usize, copy: T, most: usize) -> Option<T> {
    if let Some((_, old)) = on_list.iter_mut().find(|(l, _)| *l == id) {
        return Some(std::mem::replace(old, copy));
    }
    on_list.push((id, copy));
    (on_list.len() > most).then(|| on_list.remove(0).1)
}

/// While F2 records with the switch on: on `list`, right before the
/// upscaler, a copy of the title texture `resource` (the colour the upscaler
/// is given, in host state `state`), of its `render` size from the corner.
pub(crate) fn take(list: &crate::host::HostList, resource: This, state: u32, render: [u32; 2]) {
    if !TAKING.load(Relaxed) || !crate::live::REC_PICTURES.get() || (between_on() && generating()) {
        return;
    }
    if !CALLS.fetch_add(1, Relaxed).is_multiple_of(every()) {
        return;
    }
    if OUT.load(Relaxed) >= OUT_AT_MOST {
        MISSED.fetch_add(1, Relaxed);
        return;
    }
    let (Some(host), Some(texture)) = (crate::host::host(), crate::resource::host_resource(resource)) else {
        return;
    };
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    let size = [render[0].min(u32::try_from(desc.Width).unwrap_or(u32::MAX)), render[1].min(desc.Height)];
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.SampleDesc.Count != 1
        || pixel(desc.Format.0).is_none()
        || size.contains(&0)
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(format = desc.Format.0, ?size, "F2 pictures: what the upscaler is given is of a kind they do not know; none taken");
        });
        return;
    }
    let Some(taken) = free_one(size, desc.Format.0).or_else(|| made(&host.device, &desc, size)) else {
        return;
    };
    const COPY_SOURCE: u32 = 0x800;
    crate::list::ensure_state(list, resource, COPY_SOURCE);
    list.keep(&taken.buffer);
    let to = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(&taken.buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: taken.footprint },
    };
    let from = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let area = D3D12_BOX { left: 0, top: 0, front: 0, right: size[0], bottom: size[1], back: 1 };
    // SAFETY: an open list (its held barriers go first, by its `Deref`); live
    // resources, the texture in the copy source state, the read-back buffer
    // in the copy destination's for good.
    unsafe { list.list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&area)) };
    crate::list::ensure_state(list, resource, state);
    OUT.fetch_add(1, Relaxed);
    TAKEN.fetch_add(1, Relaxed);
    let mut on_list = lock(&ON_LIST);
    let put_out = put(&mut on_list, list.id(), taken, ON_LISTS_AT_MOST);
    PENDING.store(true, Release);
    drop(on_list);
    gone(usize::from(put_out.is_some()), true);
}

/// The host list `list` (`HostList::id`) went to the card, in the order the
/// card runs them.
pub(crate) fn submitted(list: usize) {
    if !PENDING.load(Acquire) {
        return;
    }
    let mut on_list = lock(&ON_LIST);
    if let Some(at) = on_list.iter().position(|(l, _)| *l == list) {
        let (_, copy) = on_list.remove(at);
        lock(&SENT).push(copy);
    }
    PENDING.store(!on_list.is_empty(), Release);
}

/// Frame `frame` of the recording was shown, its line stamped `clock` and
/// `since` seconds after the start: the picture sent last before it is its
/// (those sent before that one, of frames not shown, are missed).
pub(crate) fn shown(frame: u64, clock: [u16; 7], since: f64) {
    if TAKING.load(Relaxed) {
        *lock(&LAST_LINE) = Some((frame, clock, since, Instant::now()));
    }
    let mut sent = std::mem::take(&mut *lock(&SENT));
    let Some(taken) = sent.pop() else { return };
    gone(sent.len(), true);
    drop(sent);
    if !TAKING.load(Relaxed) {
        gone(1, false);
        return;
    }
    // (Its submission has begun, or is about to: the loop that said so runs
    // before it is counted.)
    let ready = Ready::Submitted(crate::host::submissions().0 + 1);
    if !tell(Told::Shown(Box::new(Job { taken, frame, clock, since, ready, kind: Kind::Given }))) {
        gone(1, true);
    }
}

/// What a picture is of.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// What the upscaler was given.
    Given,
    /// A real frame as shown (its number among frame generation's calls).
    Real(u64),
    /// An in-between frame, of a call, the first or a later one.
    Between(u64, usize),
}

/// When a copy has run.
#[derive(Clone, Copy, Debug)]
enum Ready {
    /// Once the submissions up to this one have finished.
    Submitted(u64),
    /// Once frame generation has been called so many times.
    Generated(u64),
}

struct Job {
    taken: Taken,
    frame: u64,
    clock: [u16; 7],
    since: f64,
    ready: Ready,
    kind: Kind,
}

/// The frames shown of one frame generation call: their copies, on FFX's
/// list, sent to be read back in the order they are shown ([`Shown::send`]).
pub(crate) struct Shown {
    call: u64,
    /// Its number among the recording's calls.
    number: u64,
    /// The frame line's frame and clock, and when the in-between and the
    /// real frame were shown (seconds since the start; the real frame half
    /// the time to the last call later).
    line: (u64, [u16; 7]),
    since: [f64; 2],
    real: Option<Job>,
    between: Vec<Job>,
}

impl Shown {
    /// Frame generation was called (each call, for the copies' readiness):
    /// the frames shown are taken of this call if F2 records with the
    /// switch on (one call in [`every`]), after the recording's first line.
    pub(crate) fn begin() -> Option<Shown> {
        let generated = GENERATED.fetch_add(1, Relaxed) + 1;
        GENERATED_AT.store(crate::host::now_ms(), Relaxed);
        if !TAKING.load(Relaxed) || !crate::live::REC_PICTURES.get() || !between_on() {
            return None;
        }
        let (frame, clock, since, at) = (*lock(&LAST_LINE))?;
        let number = SHOWN_CALLS.fetch_add(1, Relaxed);
        if !number.is_multiple_of(every()) {
            return None;
        }
        let now = since + at.elapsed().as_secs_f64();
        let last = std::mem::replace(&mut *lock(&LAST_CALL), now);
        let real = now + ((now - last) / 2.0).clamp(0.0, 0.05);
        Some(Shown { call: generated, number: number + 1, line: (frame, clock), since: [now, real], real: None, between: Vec::new() })
    }

    /// On FFX's `list`, a copy of `texture` (in `state`, which it is left
    /// in): the real frame (`between` none: before the in-between frames are
    /// made of it) or the in-between frame `between` (once made).
    pub(crate) fn take(&mut self, list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, state: D3D12_RESOURCE_STATES, between: Option<usize>) {
        if OUT.load(Relaxed) >= OUT_SHOWN_AT_MOST {
            MISSED.fetch_add(1, Relaxed);
            return;
        }
        let Some(host) = crate::host::host() else { return };
        // SAFETY: a live texture.
        let desc = unsafe { texture.GetDesc() };
        let size = [u32::try_from(desc.Width).unwrap_or(0), desc.Height];
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || desc.SampleDesc.Count != 1
            || pixel(desc.Format.0).is_none()
            || size.iter().any(|&n| n < 2)
        {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!(format = desc.Format.0, ?size, "F2 pictures: a frame shown is of a kind they do not know; none taken");
            });
            return;
        }
        let Some(taken) = free_one(size, desc.Format.0).or_else(|| made(&host.device, &desc, size)) else {
            return;
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&taken.buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: taken.footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let moved = (state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0) == 0;
        // SAFETY: FFX's open list, live resources; the texture moved to the
        // copy source state and back, the read-back buffer in the copy
        // destination's for good.
        unsafe {
            if moved {
                list.ResourceBarrier(&[crate::host::transition(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            if moved {
                list.ResourceBarrier(&[crate::host::transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state)]);
            }
        }
        OUT.fetch_add(1, Relaxed);
        TAKEN.fetch_add(1, Relaxed);
        let (frame, clock) = self.line;
        let since = self.since[usize::from(between.is_none())];
        let n = self.number;
        let job = Job {
            taken,
            frame,
            clock,
            since,
            ready: Ready::Generated(self.call + SHOWN_RUN),
            kind: between.map_or(Kind::Real(n), |b| Kind::Between(n, b)),
        };
        match between {
            Some(_) => self.between.push(job),
            None => self.real = Some(job),
        }
    }

    /// Sends the copies to be read back: the in-between frames, then the
    /// real one (as they are shown).
    pub(crate) fn send(self) {
        for job in self.between.into_iter().chain(self.real) {
            if !tell(Told::Shown(Box::new(job))) {
                gone(1, true);
            }
        }
    }
}

enum Told {
    Shown(Box<Job>),
    /// The recording into this file stopped.
    Save(PathBuf),
}

fn tell(what: Told) -> bool {
    static THREAD: OnceLock<Option<mpsc::Sender<Told>>> = OnceLock::new();
    THREAD
        .get_or_init(|| {
            let (to, from) = mpsc::channel();
            std::thread::Builder::new().name("F2 pictures".into()).spawn(move || keep(&from)).ok().map(|_| to)
        })
        .as_ref()
        .is_some_and(|to| to.send(what).is_ok())
}

struct Picture {
    frame: u64,
    clock: [u16; 7],
    since: f64,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
    /// What the light was multiplied by (0: not floats, shown as it is).
    exposure: f32,
    /// Texels that are no number or infinite.
    odd: u32,
    kind: Kind,
    /// Its file's name.
    name: String,
}

fn keep(from: &mpsc::Receiver<Told>) {
    let room = usize::try_from(gb() << 30).unwrap_or(usize::MAX);
    let (stops, each) = exposure_asked(std::env::var("MUD_REC_PICTURES_EXPOSURE").ok().as_deref());
    let mut look = Look::new(stops, each);
    let mut kept: VecDeque<Picture> = VecDeque::new();
    while let Ok(told) = from.recv() {
        match told {
            Told::Shown(job) => {
                let picture = read(*job, &mut look);
                gone(1, picture.is_none());
                let Some(picture) = picture else { continue };
                kept.push_back(picture);
                make_room(&mut kept, room, short());
                KEPT.store(kept.len(), Relaxed);
                KEPT_BYTES.store(kept.iter().map(|p| p.rgb.len()).sum(), Relaxed);
            }
            Told::Save(log) => {
                lock(&FREE).clear();
                look = Look::new(stops, each);
                let saving = std::mem::take(&mut kept);
                // (Counted until saved: they are let go as each is written.)
                WHOLE.store(save_all(saving, &log), Relaxed);
                KEPT_BYTES.store(0, Relaxed);
                DONE.store(crate::host::now_ms(), Relaxed);
                SAVING.store(false, Relaxed);
            }
        }
    }
}

/// Whether the PC is short of memory.
fn short() -> bool {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain structure, filled in by the call.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: as above.
    unsafe { GlobalMemoryStatusEx(&mut status) != 0 && status.ullAvailPhys < 4 << 30 }
}

/// Takes the oldest pictures out until `room` bytes hold the rest; while the
/// PC is short of memory one more than comes in each time.
fn make_room(kept: &mut VecDeque<Picture>, room: usize, short: bool) {
    let mut bytes: usize = kept.iter().map(|p| p.rgb.len()).sum();
    let mut go = if short { 2usize } else { 0 };
    while kept.len() > 1 && (bytes > room || go > 0) {
        bytes -= kept.pop_front().map_or(0, |p| p.rgb.len());
        go = go.saturating_sub(1);
    }
}

fn read(job: Job, look: &mut Look) -> Option<Picture> {
    let began = Instant::now();
    let ran = || match job.ready {
        Ready::Submitted(n) => crate::host::submissions().1 >= n,
        Ready::Generated(n) => GENERATED.load(Relaxed) >= n,
    };
    while !ran() {
        if began.elapsed() > RUN_AT_MOST {
            // (Its list holds the buffer till it has run; FFX's list does
            // not hold ours.)
            if matches!(job.ready, Ready::Generated(_)) {
                lock(&GRAVE).push(job.taken);
            }
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let f = job.taken.footprint.Footprint;
    let (width, height, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
    let pixel = pixel(f.Format.0)?;
    let half = job.kind != Kind::Given;
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy has run; the mapping spans the footprint's rows (the
    // last one without its padding).
    let (rgb, exposure, odd) = unsafe {
        job.taken.buffer.Map(0, None, Some(&mut data)).ok()?;
        let at = data.cast::<u8>().add(job.taken.footprint.Offset as usize);
        let rows = std::slice::from_raw_parts(at, pitch * (height - 1) + width * pixel.bytes());
        let made = look.picture(rows, [width, height, pitch], pixel, half);
        job.taken.buffer.Unmap(0, None);
        made
    };
    freed(job.taken);
    let (width, height) = if half { (f.Width / 2, f.Height / 2) } else { (f.Width, f.Height) };
    let mut rgb = rgb;
    if matches!(job.kind, Kind::Between(..)) {
        mark(&mut rgb, width as usize, height as usize);
    }
    let name = file_name(job.clock, job.frame, job.kind);
    Some(Picture { frame: job.frame, clock: job.clock, since: job.since, width, height, rgb, exposure, odd, kind: job.kind, name })
}

/// The in-between frames' mark: a cyan square edged black in the
/// bottom-right corner of an RGB picture of `width` x `height`.
fn mark(rgb: &mut [u8], width: usize, height: usize) {
    let side = (height / 14).max(6).min(width).min(height);
    let inset = (height / 60).min(width - side).min(height - side);
    let edge = (side / 7).max(2);
    let (x0, y0) = (width - inset - side, height - inset - side);
    for y in y0..y0 + side {
        for x in x0..x0 + side {
            let rim = x < x0 + edge || x >= x0 + side - edge || y < y0 + edge || y >= y0 + side - edge;
            let at = (y * width + x) * 3;
            if let Some(p) = rgb.get_mut(at..at + 3) {
                p.copy_from_slice(if rim { &[0, 0, 0] } else { &[0, 255, 255] });
            }
        }
    }
}

/// How float pictures are made 8-bit.
struct Look {
    /// Stops more than measured; each picture measured on itself.
    stops: f32,
    each: bool,
    /// The recording's exposure, once measured.
    fixed: Option<f32>,
    /// 8-bit sRGB of each half (by its bits), for the exposure of these bits.
    table: Vec<u8>,
    table_for: Option<u32>,
}

impl Look {
    fn new(stops: f32, each: bool) -> Self {
        Look { stops, each, fixed: None, table: Vec::new(), table_for: None }
    }

    /// A picture's 8-bit RGB from `rows` of `[width, height, pitch]`, the
    /// exposure it was made with (0: not floats), and how many of its texels
    /// are no number or infinite.
    /// With `half`: at half the size each way, each texel the mean of 2 x 2
    /// (magenta if one of them is no number or infinite).
    fn picture(&mut self, rows: &[u8], [width, height, pitch]: [usize; 3], pixel: Pixel, half: bool) -> (Vec<u8>, f32, u32) {
        let bytes = pixel.bytes();
        let line = move |y: usize| &rows[y * pitch..][..width * bytes];
        let exposure = if pixel.float() {
            let exposure = self.exposure(rows, [width, height, pitch], pixel);
            if self.table_for != Some(exposure.to_bits()) {
                self.table = tone_table(exposure);
                self.table_for = Some(exposure.to_bits());
            }
            exposure
        } else {
            0.0
        };
        let table = &self.table;
        // A texel's 8-bit RGB, none if it is no number or infinite.
        let texel = |p: &[u8]| -> Option<[u8; 3]> {
            if !pixel.float() {
                return Some(plain(pixel, p));
            }
            let h = halves(pixel, p);
            (!h.iter().any(|h| h & 0x7c00 == 0x7c00)).then(|| h.map(|h| table[usize::from(h)]))
        };
        let mut odd = 0;
        if !half {
            let mut rgb = Vec::with_capacity(width * height * 3);
            for y in 0..height {
                for p in line(y).chunks_exact(bytes) {
                    rgb.extend(texel(p).unwrap_or_else(|| {
                        odd += 1;
                        ODD
                    }));
                }
            }
            return (rgb, exposure, odd);
        }
        let (w, h) = (width / 2, height / 2);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let (a, b) = (line(2 * y), line(2 * y + 1));
            for (pa, pb) in a.chunks_exact(2 * bytes).zip(b.chunks_exact(2 * bytes)) {
                let mut sum = [0u16; 3];
                let mut bad = false;
                for p in [&pa[..bytes], &pa[bytes..], &pb[..bytes], &pb[bytes..]] {
                    match texel(p) {
                        Some(t) => {
                            for (s, t) in sum.iter_mut().zip(t) {
                                *s += u16::from(t);
                            }
                        }
                        None => {
                            odd += 1;
                            bad = true;
                        }
                    }
                }
                rgb.extend(if bad { ODD } else { sum.map(|s| ((s + 2) / 4) as u8) });
            }
        }
        (rgb, exposure, odd)
    }

    fn exposure(&mut self, rows: &[u8], shape: [usize; 3], pixel: Pixel) -> f32 {
        if let Some(fixed) = self.fixed.filter(|_| !self.each) {
            return fixed;
        }
        let stops = 2f32.powf(self.stops);
        match measured(rows, shape, pixel) {
            Some(e) => {
                let e = e * stops;
                if !self.each {
                    self.fixed = Some(e);
                }
                e
            }
            // (Black, or nearly: as it is.)
            None => stops,
        }
    }
}

/// The exposure that puts the mean of a picture's light (by its logarithm,
/// over every eighth texel each way) at mid grey; `None` for a picture
/// mostly black.
fn measured(rows: &[u8], [width, height, pitch]: [usize; 3], pixel: Pixel) -> Option<f32> {
    let (mut sum, mut n, mut lit) = (0f64, 0u32, 0u32);
    for y in (0..height).step_by(8) {
        let line = &rows[y * pitch..][..width * pixel.bytes()];
        for p in line.chunks_exact(pixel.bytes()).step_by(8) {
            let [r, g, b] = halves(pixel, p).map(from_half);
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            if !l.is_finite() {
                continue;
            }
            n += 1;
            lit += u32::from(l > 1e-5);
            sum += f64::from(l.max(1e-6).ln());
        }
    }
    if n == 0 || lit * 4 < n {
        return None;
    }
    let mean = (sum / f64::from(n)).exp() as f32;
    Some((MID_GREY / mean).clamp(1.0 / 65536.0, 65536.0))
}

/// A float texel's red, green and blue as halves' bits.
fn halves(pixel: Pixel, p: &[u8]) -> [u16; 3] {
    let word = |n: usize| u32::from_le_bytes([p[n], p[n + 1], p[n + 2], p[n + 3]]);
    let half = |n: usize| u16::from_le_bytes([p[n], p[n + 1]]);
    match pixel {
        Pixel::F16 => [half(0), half(2), half(4)],
        Pixel::F32 => [0, 4, 8].map(|n| to_half(f32::from_bits(word(n)))),
        Pixel::R11G11B10 => {
            let v = word(0);
            [small(v & 0x7ff, 6), small((v >> 11) & 0x7ff, 6), small(v >> 22, 5)]
        }
        Pixel::Rgb9E5 => {
            let v = word(0);
            let scale = 2f32.powi((v >> 27) as i32 - 24);
            [v & 0x1ff, (v >> 9) & 0x1ff, (v >> 18) & 0x1ff].map(|m| to_half(m as f32 * scale))
        }
        _ => [0; 3],
    }
}

/// A texel ready to show as 8-bit RGB.
fn plain(pixel: Pixel, p: &[u8]) -> [u8; 3] {
    match pixel {
        Pixel::Bgra8 => [p[2], p[1], p[0]],
        Pixel::Rgb10A2 => {
            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            [v & 0x3ff, (v >> 10) & 0x3ff, (v >> 20) & 0x3ff].map(|c| ((c * 255 + 511) / 1023) as u8)
        }
        _ => [p[0], p[1], p[2]],
    }
}

/// A float of 5 bits of exponent and `man` of mantissa, no sign (of
/// R11G11B10), as a half's bits.
fn small(v: u32, man: u32) -> u16 {
    (((v >> man) << 10) | ((v & ((1 << man) - 1)) << (10 - man))) as u16
}

fn from_half(h: u16) -> f32 {
    let (sign, exp, man) = (h >> 15, (h >> 10) & 31, h & 1023);
    let v = match exp {
        0 => f32::from(man) / 16_777_216.0,
        31 if man == 0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + f32::from(man) / 1024.0) * 2f32.powi(i32::from(exp) - 15),
    };
    if sign == 1 { -v } else { v }
}

/// A float as a half's bits (cut, not rounded; past the greatest half, the
/// greatest).
fn to_half(v: f32) -> u16 {
    let sign = if v.is_sign_negative() { 0x8000 } else { 0 };
    let a = v.abs();
    if a.is_nan() {
        return 0x7e00;
    }
    if a.is_infinite() {
        return sign | 0x7c00;
    }
    if a >= 65504.0 {
        return sign | 0x7bff;
    }
    if a < SMALLEST_NORMAL {
        return sign | (a * 16_777_216.0).round() as u16;
    }
    let bits = a.to_bits();
    sign | ((((bits >> 23) - 112) << 10) | ((bits >> 13) & 0x3ff)) as u16
}

/// The least half that is not subnormal, 2^-14.
const SMALLEST_NORMAL: f32 = f32::from_bits(0x3880_0000);

/// Each half's 8-bit sRGB after `exposure` and the curve.
fn tone_table(exposure: f32) -> Vec<u8> {
    (0..=u16::MAX).map(|h| tone(from_half(h) * exposure)).collect()
}

/// Light as 8-bit sRGB, through ACES's filmic curve (Narkowicz's fit).
fn tone(x: f32) -> u8 {
    if x.is_nan() || x <= 0.0 {
        return 0;
    }
    let x = x.min(1e4);
    let c = ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

/// "02:53:19.695", as the recording's lines begin.
fn clock_text(c: [u16; 7]) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", c[3], c[4], c[5], c[6])
}

/// `02-53-19.695_f000123.png`: its frame's line's clock, and the frame; of a
/// frame shown, then its number among frame generation's calls and whether
/// real or in-between (`_s000457_between.png`, a later one of the call
/// `_between2`; `_s000457_real.png`: by name, as they are shown).
fn file_name(clock: [u16; 7], frame: u64, kind: Kind) -> String {
    let stem = format!("{:02}-{:02}-{:02}.{:03}_f{frame:06}", clock[3], clock[4], clock[5], clock[6]);
    match kind {
        Kind::Given => format!("{stem}.png"),
        Kind::Real(n) => format!("{stem}_s{n:06}_real.png"),
        Kind::Between(n, 0) => format!("{stem}_s{n:06}_between.png"),
        Kind::Between(n, b) => format!("{stem}_s{n:06}_between{}.png", b + 1),
    }
}

/// What the list calls a picture's kind.
fn kind_text(kind: Kind) -> &'static str {
    match kind {
        Kind::Given => "given the upscaler",
        Kind::Real(_) => "real frame shown",
        Kind::Between(..) => "in-between frame shown",
    }
}

fn listed(kept: &VecDeque<Picture>) -> String {
    let mut out = String::from("file,frame,clock,seconds since the start,exposure,texels no number or infinite,kind\n");
    for p in kept {
        let exposure = if p.exposure > 0.0 { format!("{}", p.exposure) } else { String::new() };
        let _ = writeln!(
            out,
            "{},{},{},{:.3},{exposure},{},{}",
            p.name,
            p.frame,
            clock_text(p.clock),
            p.since,
            p.odd,
            kind_text(p.kind)
        );
    }
    out
}

/// The frame a line of the recording is the line of (`02:53:19.695
/// +00:02.9  frame 123 ...`).
fn frame_of(line: &str) -> Option<u64> {
    let mut words = line.split_whitespace().skip(2);
    (words.next() == Some("frame")).then(|| words.next()?.parse().ok()).flatten()
}

/// Of the recording `log`: its lines from a few before the first of
/// `frames` to a few after the last, and which of them is each frame's.
fn lines_of<'a>(log: &'a str, frames: &[u64]) -> (Vec<&'a str>, Vec<Option<usize>>) {
    let lines: Vec<&str> = log.lines().collect();
    let at: HashMap<u64, usize> = lines.iter().enumerate().filter_map(|(n, l)| Some((frame_of(l)?, n))).collect();
    let found: Vec<Option<usize>> = frames.iter().map(|f| at.get(f).copied()).collect();
    let (Some(first), Some(last)) = (found.iter().flatten().min(), found.iter().flatten().max()) else {
        return (Vec::new(), vec![None; frames.len()]);
    };
    let from = first.saturating_sub(AROUND);
    let to = (last + AROUND + 1).min(lines.len());
    (lines[from..to].to_vec(), found.iter().map(|n| n.map(|n| n - from)).collect())
}

/// `s` as a JavaScript string, safe inside a script element.
fn js(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003c"),
            '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A page that steps through the pictures (the arrow keys, shift for ten;
/// space plays them at the pace they were shown) with the recording's lines
/// around each one's frame. A click on the picture shows its texels as they
/// are (one to a screen pixel, scrolled), and again fits it to the window,
/// smoothly: shrunk texel by texel it would show patterns not there.
fn flipbook(title: &str, kept: &VecDeque<Picture>, log: &str) -> String {
    let frames: Vec<u64> = kept.iter().map(|p| p.frame).collect();
    let (lines, at) = lines_of(log, &frames);
    let mut out = String::from(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<title>",
    );
    out.push_str(&title.replace('&', "&amp;").replace('<', "&lt;"));
    out.push_str(FLIPBOOK_HEAD);
    out.push_str("const LINES=[");
    for line in &lines {
        out.push_str(&js(line));
        out.push_str(",\n");
    }
    out.push_str("];\nconst PICS=[");
    for (p, at) in kept.iter().zip(&at) {
        let at = at.map_or(-1, |n| n as i64);
        let _ = writeln!(out, "[{},{:.3},{at}],", js(&p.name), p.since);
    }
    out.push_str("];\n");
    out.push_str(FLIPBOOK_SCRIPT);
    out
}

const FLIPBOOK_HEAD: &str = "</title>
<style>
body{margin:0;background:#111;color:#ddd;font:13px Consolas,ui-monospace,monospace}
#top{padding:6px 10px;display:flex;gap:10px;align-items:center}
#at{flex:1}
#view{height:calc(100vh - 220px);overflow:auto}
#view img{display:block;margin:0 auto;max-width:100%;max-height:100%;cursor:zoom-in}
#view.full img{max-width:none;max-height:none;image-rendering:pixelated;cursor:zoom-out}
#hint{color:#888}
#log{padding:6px 10px;height:160px;overflow:auto;white-space:pre}
.now{background:#2b3a55;color:#fff}
</style>
<div id=\"top\"><button id=\"play\">play</button><input id=\"at\" type=\"range\" min=\"0\" value=\"0\"><span id=\"name\"></span><span id=\"hint\">arrows step (shift: ten), space plays, a click on the picture: its texels as they are</span></div>
<div id=\"view\"><img id=\"pic\" alt=\"\"></div>
<div id=\"log\"></div>
<script>
";

const FLIPBOOK_SCRIPT: &str = "const $=id=>document.getElementById(id);
const pic=$('pic'),log=$('log'),at=$('at'),nm=$('name'),play=$('play');
at.max=Math.max(0,PICS.length-1);
let i=0,timer=0;
function show(n){
  if(!PICS.length)return;
  i=Math.max(0,Math.min(PICS.length-1,n));at.value=i;
  const p=PICS[i];pic.src=p[0];nm.textContent=(i+1)+' / '+PICS.length+'   '+p[0];
  log.textContent='';
  if(p[2]<0){log.textContent='(the recording has no line of this frame)';return}
  for(let j=Math.max(0,p[2]-4);j<=Math.min(LINES.length-1,p[2]+4);j++){
    const d=document.createElement('div');d.textContent=LINES[j];if(j===p[2])d.className='now';log.appendChild(d)}
}
function stop(){clearTimeout(timer);timer=0;play.textContent='play'}
function step(){show(i+1);if(i>=PICS.length-1){stop();return}
  timer=setTimeout(step,Math.max(10,(PICS[i+1][1]-PICS[i][1])*1000))}
play.onclick=()=>{play.blur();if(timer){stop();return}if(i>=PICS.length-1)i=-1;play.textContent='pause';timer=setTimeout(step,0)};
at.oninput=()=>{stop();show(+at.value)};
pic.onclick=()=>$('view').classList.toggle('full');
addEventListener('keydown',e=>{if(e.target===at)return;const s=e.shiftKey?10:1;
  if(e.key==='ArrowRight'){stop();show(i+s)}else if(e.key==='ArrowLeft'){stop();show(i-s)}
  else if(e.key===' '){e.preventDefault();play.onclick()}});
show(0);
</script>
";

/// Writes the pictures kept of the recording `log` to their folder; whether
/// all of them went.
fn save_all(kept: VecDeque<Picture>, log: &Path) -> bool {
    if kept.is_empty() {
        tracing::warn!(missed = MISSED.load(Relaxed), "F2 pictures: none was kept");
        return false;
    }
    let folder = folder_of(log);
    if let Err(e) = std::fs::create_dir_all(&folder) {
        tracing::warn!(error = %e, folder = %folder.display(), "F2 pictures: no folder to save them in");
        return false;
    }
    TO_SAVE.store(kept.len(), Relaxed);
    let failed = AtomicUsize::new(0);
    let write = |name: &str, bytes: &[u8]| {
        if let Err(e) = std::fs::write(folder.join(name), bytes) {
            tracing::warn!(error = %e, name, "F2 pictures: not saved");
            failed.fetch_add(1, Relaxed);
        }
    };
    write("pictures.csv", listed(&kept).as_bytes());
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let title = log.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    write("flipbook.html", flipbook(&title, &kept, &text).as_bytes());
    drop(text);
    let total = kept.len();
    let pictures = Mutex::new(kept.into_iter());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
                // SAFETY: this thread's own priority.
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
                loop {
                    let next = pictures.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some(p) = next else { return };
                    let png = crate::png::png(p.width, p.height, &p.rgb);
                    if let Err(e) = std::fs::write(folder.join(&p.name), png)
                        && failed.fetch_add(1, Relaxed) == 0
                    {
                        tracing::warn!(error = %e, "F2 pictures: a picture was not saved");
                    }
                    SAVED.fetch_add(1, Relaxed);
                }
            });
        }
    });
    tracing::info!(
        kept = total,
        missed = MISSED.load(Relaxed),
        not_saved = failed.load(Relaxed),
        folder = %folder.display(),
        "F2 pictures: saved"
    );
    failed.load(Relaxed) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(frame: u64, bytes: usize) -> Picture {
        let clock = [2026, 12, 3, 2, 53, 19, 695 + frame as u16];
        Picture {
            frame,
            clock,
            kind: Kind::Given,
            name: file_name(clock, frame, Kind::Given),
            since: frame as f64 / 60.0,
            width: 1,
            height: 1,
            rgb: vec![0; bytes],
            exposure: 0.5,
            odd: 0,
        }
    }

    #[test]
    fn a_picture_is_named_by_its_frames_line() {
        assert_eq!(file_name([2026, 12, 3, 2, 53, 19, 695], 123, Kind::Given), "02-53-19.695_f000123.png");
        assert_eq!(file_name([2026, 12, 3, 23, 5, 9, 7], 1_234_567, Kind::Given), "23-05-09.007_f1234567.png");
        // The frames shown: by name in the order they are shown.
        let c = [2026, 12, 3, 2, 53, 19, 695];
        let names = [Kind::Between(457, 0), Kind::Between(457, 1), Kind::Real(457), Kind::Between(458, 0)].map(|k| file_name(c, 123, k));
        assert_eq!(names[0], "02-53-19.695_f000123_s000457_between.png");
        assert_eq!(names[1], "02-53-19.695_f000123_s000457_between2.png");
        assert_eq!(names[2], "02-53-19.695_f000123_s000457_real.png");
        assert!(names.is_sorted(), "{names:?}");
        assert_eq!(clock_text([2026, 12, 3, 2, 53, 19, 5]), "02:53:19.005");
        let log = Path::new(r"C:\x\recordings\recording-2026-12-03-025316.txt");
        assert_eq!(folder_of(log), Path::new(r"C:\x\recordings\recording-2026-12-03-025316-pictures"));
    }

    #[test]
    fn the_exposure_asked_for() {
        assert_eq!(exposure_asked(None), (0.0, false));
        assert_eq!(exposure_asked(Some(" 1.5 ")), (1.5, false));
        assert_eq!(exposure_asked(Some("-2")), (-2.0, false));
        assert_eq!(exposure_asked(Some("each")), (0.0, true));
        assert_eq!(exposure_asked(Some("EACH")), (0.0, true));
        assert_eq!(exposure_asked(Some("x")), (0.0, false));
        assert_eq!(exposure_asked(Some("99")), (16.0, false));
    }

    #[test]
    fn halves_go_both_ways() {
        for v in [0.0f32, 1.0, 0.5, 2.0, 0.18, 1000.0, 65504.0, SMALLEST_NORMAL, 1e-6, -3.0] {
            let back = from_half(to_half(v));
            assert!((back - v).abs() <= v.abs() / 512.0 + 1e-7, "{v} came back {back}");
        }
        assert_eq!(to_half(1.0), 0x3c00);
        assert_eq!(to_half(-2.0), 0xc000);
        assert_eq!(to_half(1e6), 0x7bff);
        assert_eq!(to_half(f32::INFINITY), 0x7c00);
        assert_eq!(to_half(f32::NAN) & 0x7c00, 0x7c00);
        assert!(from_half(0x7e00).is_nan());
        assert_eq!(from_half(0x7c00), f32::INFINITY);
    }

    #[test]
    fn small_floats_read_as_halves() {
        // 1.0: exponent 15, mantissa 0, in 11 and in 10 bits.
        assert_eq!(small(15 << 6, 6), 0x3c00);
        assert_eq!(small(15 << 5, 5), 0x3c00);
        // 1.5: the mantissa's top bit.
        assert_eq!(from_half(small((15 << 6) | 32, 6)), 1.5);
        assert_eq!(from_half(small((15 << 5) | 16, 5)), 1.5);
        // R11G11B10 of (1, 2, 0.5).
        let v = (15u32 << 6) | ((16u32 << 6) << 11) | ((14u32 << 5) << 22);
        assert_eq!(halves(Pixel::R11G11B10, &v.to_le_bytes()).map(from_half), [1.0, 2.0, 0.5]);
        // R9G9B9E5 of (1, 0.5, 0): mantissas 256 and 128, exponent 16.
        let v = 256u32 | (128 << 9) | (16 << 27);
        assert_eq!(halves(Pixel::Rgb9E5, &v.to_le_bytes()).map(from_half), [1.0, 0.5, 0.0]);
    }

    #[test]
    fn the_formats_known() {
        assert_eq!(pixel(10), Some(Pixel::F16));
        assert_eq!(pixel(26), Some(Pixel::R11G11B10));
        assert_eq!(pixel(87), Some(Pixel::Bgra8));
        assert_eq!(pixel(45), None);
        assert!(Pixel::F16.float() && !Pixel::Rgba8.float());
        let v: u32 = 1023 | (511 << 10);
        assert_eq!(plain(Pixel::Rgb10A2, &v.to_le_bytes()), [255, 127, 0]);
        assert_eq!(plain(Pixel::Bgra8, &[1, 2, 3, 4]), [3, 2, 1]);
    }

    #[test]
    fn the_curve_climbs_from_black_to_white() {
        let table = tone_table(1.0);
        assert_eq!(table.len(), 65536);
        assert_eq!(table[usize::from(to_half(0.0))], 0);
        assert_eq!(table[usize::from(to_half(-1.0))], 0);
        assert_eq!(table[usize::from(to_half(1e4))], 255);
        // Mid grey shows near the middle.
        let grey = table[usize::from(to_half(0.18))];
        assert!((120..=160).contains(&grey), "{grey}");
        let mut last = 0;
        for h in 0..0x7c00u16 {
            assert!(table[usize::from(h)] >= last, "at {h:#x}");
            last = table[usize::from(h)];
        }
    }

    /// Rows of half texels (RGBA), all of `value` but every `odd`-th.
    fn rows(width: usize, height: usize, value: f32) -> Vec<u8> {
        let texel: Vec<u8> = [value, value, value, 1.0].iter().flat_map(|v| to_half(*v).to_le_bytes()).collect();
        texel.repeat(width * height)
    }

    #[test]
    fn the_exposure_puts_the_mean_at_mid_grey_and_stays() {
        let (w, h) = (32, 16);
        let bright = rows(w, h, 4.0);
        let e = measured(&bright, [w, h, w * 8], Pixel::F16).unwrap();
        assert!((e * 4.0 - MID_GREY).abs() < 1e-3, "{e}");
        assert_eq!(measured(&rows(w, h, 0.0), [w, h, w * 8], Pixel::F16), None);
        // Fixed from the first picture not black, whatever comes after.
        let mut look = Look::new(1.0, false);
        let (_, black, _) = look.picture(&rows(w, h, 0.0), [w, h, w * 8], Pixel::F16, false);
        assert_eq!(black, 2.0);
        let (rgb, first, odd) = look.picture(&bright, [w, h, w * 8], Pixel::F16, false);
        assert!((first - 2.0 * MID_GREY / 4.0).abs() < 1e-3, "{first}");
        assert_eq!((rgb.len(), odd), (w * h * 3, 0));
        let (_, later, _) = look.picture(&rows(w, h, 0.25), [w, h, w * 8], Pixel::F16, false);
        assert_eq!(later, first);
        // Each on itself.
        let mut each = Look::new(0.0, true);
        let (_, a, _) = each.picture(&bright, [w, h, w * 8], Pixel::F16, false);
        let (_, b, _) = each.picture(&rows(w, h, 0.25), [w, h, w * 8], Pixel::F16, false);
        assert!((a * 16.0 - b).abs() < 1e-2 * b, "{a} {b}");
    }

    #[test]
    fn texels_of_no_number_show_magenta() {
        let (w, h) = (4, 2);
        let mut bytes = rows(w, h, 0.5);
        bytes[8..10].copy_from_slice(&0x7e00u16.to_le_bytes());
        bytes[16 + 2..16 + 4].copy_from_slice(&0x7c00u16.to_le_bytes());
        let (rgb, _, odd) = Look::new(0.0, false).picture(&bytes, [w, h, w * 8], Pixel::F16, false);
        assert_eq!(odd, 2);
        assert_eq!(rgb[3..6], ODD);
        assert_eq!(rgb[6..9], ODD);
        assert_ne!(rgb[0..3], ODD);
    }

    /// Halved, each texel the mean of 2 x 2; one of no number makes its
    /// texel magenta.
    #[test]
    fn a_half_picture_averages_four_texels() {
        let (w, h) = (4, 2);
        // RGBA8: the left pair black and white, the right pair grey.
        let mut bytes = Vec::new();
        for _ in 0..h {
            bytes.extend([0, 0, 0, 255, 255, 255, 255, 255, 100, 100, 100, 255, 100, 100, 100, 255]);
        }
        let (rgb, exposure, odd) = Look::new(0.0, false).picture(&bytes, [w, h, w * 4], Pixel::Rgba8, true);
        assert_eq!((rgb, exposure, odd), (vec![128, 128, 128, 100, 100, 100], 0.0, 0));
        let mut floats = rows(w, h, 0.5);
        floats[8..10].copy_from_slice(&0x7e00u16.to_le_bytes());
        let (rgb, _, odd) = Look::new(0.0, false).picture(&floats, [w, h, w * 8], Pixel::F16, true);
        assert_eq!(odd, 1);
        assert_eq!(rgb[..3], ODD);
        assert_ne!(rgb[3..6], ODD);
    }

    /// The in-between frames' mark: cyan edged black in the bottom-right
    /// corner, nothing else touched.
    #[test]
    fn the_mark_is_in_the_bottom_right_corner() {
        let (w, h) = (192, 108);
        let mut rgb = vec![7u8; w * h * 3];
        mark(&mut rgb, w, h);
        let at = |x: usize, y: usize| [rgb[(y * w + x) * 3], rgb[(y * w + x) * 3 + 1], rgb[(y * w + x) * 3 + 2]];
        let (side, inset) = (h / 14, h / 60);
        let (x0, y0) = (w - inset - side, h - inset - side);
        assert_eq!(at(x0, y0), [0, 0, 0]);
        assert_eq!(at(x0 + side / 2, y0 + side / 2), [0, 255, 255]);
        assert_eq!(at(w - 1, h - 1), [7, 7, 7]);
        assert_eq!(at(0, 0), [7, 7, 7]);
        assert_eq!(at(x0 - 1, y0 + side / 2), [7, 7, 7]);
        let touched = rgb.chunks_exact(3).filter(|p| *p != [7, 7, 7]).count();
        assert_eq!(touched, side * side);
        // A picture too small for the mark's inset still takes it whole.
        let mut tiny = vec![7u8; 6 * 6 * 3];
        mark(&mut tiny, 6, 6);
        assert!(tiny.chunks_exact(3).any(|p| p == [0, 255, 255]));
    }

    #[test]
    fn copies_on_lists_move_as_the_lists_go() {
        let mut on_list = Vec::new();
        assert_eq!(put(&mut on_list, 7, 1, 2), None);
        assert_eq!(put(&mut on_list, 8, 2, 2), None);
        // The list made again before it was sent: the old copy goes.
        assert_eq!(put(&mut on_list, 7, 3, 2), Some(1));
        // Past the most lists, the oldest's goes.
        assert_eq!(put(&mut on_list, 9, 4, 2), Some(3));
        assert_eq!(on_list, vec![(8, 2), (9, 4)]);
    }

    #[test]
    fn the_oldest_pictures_go_for_room() {
        let mut kept: VecDeque<Picture> = (0..5).map(|f| picture(f, 10)).collect();
        make_room(&mut kept, 30, false);
        assert_eq!(kept.iter().map(|p| p.frame).collect::<Vec<_>>(), [2, 3, 4]);
        make_room(&mut kept, 1000, true);
        assert_eq!(kept.iter().map(|p| p.frame).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn the_list_names_each_picture_with_its_frame_and_time() {
        let kept: VecDeque<Picture> = [picture(3, 1)].into();
        let csv = listed(&kept);
        let mut lines = csv.lines();
        assert!(lines.next().unwrap().starts_with("file,frame,clock"));
        assert_eq!(lines.next(), Some("02-53-19.698_f000003.png,3,02:53:19.698,0.050,0.5,0,given the upscaler"));
    }

    #[test]
    fn the_flipbook_finds_each_frames_line() {
        let log = "Mudskipper recording\n\
            02:53:19.695 +00:00.0  frame 1 16.6 ms | card\n\
            02:53:19.711 +00:00.0  HITCH frame 1 16.6 ms\n\
            02:53:19.712 +00:00.0  frame 2 16.6 ms | card\n\
            02:53:19.728 +00:00.1  frame 3 16.6 ms | card\n\
            02:53:19.800 +00:00.1  MARK 1 ---- (F4)\n";
        assert_eq!(frame_of("02:53:19.712 +00:00.0  frame 2 16.6 ms"), Some(2));
        assert_eq!(frame_of("02:53:19.711 +00:00.0  HITCH frame 1 16.6 ms"), None);
        let (lines, at) = lines_of(log, &[2, 3, 9]);
        assert_eq!(lines.len(), 6);
        assert_eq!(at, [Some(3), Some(4), None]);
        assert_eq!(lines_of(log, &[9]).1, [None]);
        let page = flipbook("rec<1>.txt", &[picture(2, 3)].into(), log);
        assert!(page.contains("const PICS=[[\"02-53-19.697_f000002.png\",0.033,3],"));
        assert!(page.contains("<title>rec&lt;1>.txt</title>"));
        assert!(!page.contains("rec<1>"));
    }

    #[test]
    fn strings_are_safe_in_the_script() {
        assert_eq!(js(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(js("</script>"), "\"\\u003c/script>\"");
        assert_eq!(js("a\tb"), "\"a\\u0009b\"");
        assert_eq!(js("a · b"), "\"a · b\"");
    }
}
