//! F2's pictures, from Mudskipper's (`mudskipper-gpu` `overlay/pictures.rs`,
//! GPL-3.0-or-later): while F2's recording runs (`super::record`) and
//! `CMAC_REC_PICTURES=1` is given (off by default), the picture the upscaler
//! is given (the colour DLSS or FSR takes in, at the render size: before the
//! upscaling and before the game's UI) is copied in the title's list right
//! before the upscaler is recorded there (`crate::dlss` `dispatch`, for both
//! upscalers), read back once that list has run on the card, made 8-bit RGB
//! and kept in memory: one upscaling in `CMAC_REC_PICTURES_EVERY` (1), the
//! last `CMAC_REC_PICTURES_GB` (4) of them, fewer if the PC's memory runs
//! short. Nothing is compressed or written until F2 stops. Then they go
//! beside the recording, into a folder of its name ending `-pictures`: a PNG
//! each, named by its frame's line in the recording
//! (`02-53-19.695_f000123.png` for `02:53:19.695 +00:02.9  frame 123 ...`),
//! `pictures.csv`, and `flipbook.html`, which steps through them with the
//! recording's lines of their frames beside them.
//!
//! A picture's frame is the first one shown after its list was submitted
//! (`crate::queue`'s submission tells [`submitted`]). The copy's list holds
//! the read-back buffer until the list is reset, which is only after its
//! submission finished on the card ([`OnList`]): there the picture is
//! handed to the pictures' thread. A list reset without having been
//! submitted gives its picture up (counted as missed).
//!
//! What the upscaler is given is light as it is (floats): it is made 8-bit
//! with one exposure for the whole recording, measured on the first picture
//! that is not black, through ACES's filmic curve, so that the pictures
//! compare with each other; it is not the game's own tone curve. A texel
//! that is no number or infinite is drawn magenta, and counted.
//!
//! Left out from Mudskipper's: the frames frame generation shows (its
//! in-between frames are made by DLSS or FSR's own runtime here, on lists
//! of theirs). The exposure switch is `CMAC_REC_PICTURES_EXPOSURE` ([`fixed_exposure`]).
//!
//! With the switch off, the upscaler's dispatch reads one atomic here and
//! the submission one more; nothing else runs.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, mpsc};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::object::This;

/// Copies taken and not yet read back or let go, at most; one more is missed.
const OUT_AT_MOST: u64 = 12;
/// Read-back buffers kept, at most, for use again.
const FREE_AT_MOST: usize = 24;
/// Lists holding a copy not yet submitted, at most (past it the oldest is
/// given up).
const ON_LISTS_AT_MOST: usize = 16;
/// A texel that is no number or infinite.
const ODD: [u8; 3] = [255, 0, 255];
/// Where the exposure puts the mean of a picture's light (by its logarithm).
const MID_GREY: f32 = 0.18;
/// The recording's lines the flipbook holds before the first picture's frame
/// and after the last one's.
const AROUND: usize = 6;
/// The corner says how the saving ended for this long (ms).
const DONE_SHOWN_MS: u64 = 4000;

/// F2's recording runs with the switch on: pictures are taken.
static TAKING: AtomicBool = AtomicBool::new(false);
/// The upscalings while taking (for one in every so many).
static CALLS: AtomicU64 = AtomicU64::new(0);
/// Copies taken and not yet read back or let go.
static OUT: AtomicU64 = AtomicU64::new(0);
/// Of the recording: copies taken, pictures missed and kept.
static TAKEN: AtomicU64 = AtomicU64::new(0);
static MISSED: AtomicU64 = AtomicU64::new(0);
static KEPT: AtomicUsize = AtomicUsize::new(0);
/// Saving, how many saved of how many; when the last saving ended
/// (`crate::host::now_ms`) and whether all of it was saved.
static SAVING: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicUsize = AtomicUsize::new(0);
static TO_SAVE: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
static WHOLE: AtomicBool = AtomicBool::new(false);
/// The recording's frame lines so far ([`shown`]).
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Some list holds a copy not yet submitted.
static PENDING: AtomicBool = AtomicBool::new(false);
/// The recording's file and its start, while it runs.
static LOG: Mutex<Option<(PathBuf, Instant)>> = Mutex::new(None);
/// Read-back buffers not in use.
static FREE: Mutex<Vec<Taken>> = Mutex::new(Vec::new());
/// Copies on title lists not yet submitted, by title list, oldest first.
static ON_LIST: Mutex<Vec<(usize, Arc<Sent>)>> = Mutex::new(Vec::new());

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A whole number above 0 from the environment, else `otherwise`.
fn number(value: Option<&str>, otherwise: u64) -> u64 {
    value.and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(otherwise)
}

/// Whether pictures are taken with F2 (`CMAC_REC_PICTURES`, off).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_REC_PICTURES").is_ok_and(|v| !matches!(v.trim(), "" | "0" | "off")))
}

/// One upscaling in so many is kept (`CMAC_REC_PICTURES_EVERY`, 1).
fn every() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| number(std::env::var("CMAC_REC_PICTURES_EVERY").ok().as_deref(), 1))
}

/// The memory the pictures are kept in, GB (`CMAC_REC_PICTURES_GB`, 4).
fn gb() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| number(std::env::var("CMAC_REC_PICTURES_GB").ok().as_deref(), 4))
}

/// One exposure for every recording (`CMAC_REC_PICTURES_EXPOSURE`, a positive
/// number; unset: measured on each recording's first picture that is not
/// black). Two runs compared picture by picture then share one tone curve;
/// measured, a run whose first picture is dark gets a far lower exposure than
/// the others (0.011 against 0.15 on 2026-12-25), and its pictures lose the
/// detail a comparison looks at.
fn fixed_exposure() -> Option<f32> {
    static E: OnceLock<Option<f32>> = OnceLock::new();
    *E.get_or_init(|| exposure_of(std::env::var("CMAC_REC_PICTURES_EXPOSURE").ok().as_deref()))
}

/// [`fixed_exposure`] of a value: a finite number above 0, else none.
fn exposure_of(value: Option<&str>) -> Option<f32> {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|e| e.is_finite() && *e > 0.0)
}

/// Beside the recording `log`: a folder of its name ending `-pictures`.
fn folder_of(log: &Path) -> PathBuf {
    let stem = log.file_stem().map_or_else(|| "recording".into(), |s| s.to_string_lossy());
    log.with_file_name(format!("{stem}-pictures"))
}

/// Whether the upscaler's dispatch is to call [`take`].
#[inline]
pub(crate) fn taking() -> bool {
    TAKING.load(Relaxed)
}

/// F2's recording into `log` began at `began`: with the switch on, pictures
/// are taken from now. The line for the recording's head, with the switch on.
pub(crate) fn begin(log: &Path, began: Instant) -> Option<String> {
    if !on() {
        return None;
    }
    clear();
    CALLS.store(0, Relaxed);
    TAKEN.store(0, Relaxed);
    MISSED.store(0, Relaxed);
    KEPT.store(0, Relaxed);
    FRAMES.store(0, Relaxed);
    *lock(&LOG) = Some((log.to_path_buf(), began));
    TAKING.store(true, Relaxed);
    Some(format!(
        "PICTURES on (CMAC_REC_PICTURES): the picture the upscaler is given, one upscaling in {}, the last {} GB kept in memory, saved when F2 stops into {}: a PNG each named by its frame's line (clock, frame), pictures.csv and flipbook.html; exposure {}",
        every(),
        gb(),
        folder_of(log).display(),
        fixed_exposure().map_or_else(|| "measured on the first picture not black".to_string(), |e| format!("{e} for every recording (CMAC_REC_PICTURES_EXPOSURE)"))
    ))
}

/// F2's recording stopped: no more pictures are taken. The line for it,
/// with the switch on.
pub(crate) fn end() -> Option<String> {
    if !on() {
        return None;
    }
    TAKING.store(false, Relaxed);
    clear();
    let taken = TAKEN.load(Relaxed);
    if taken == 0 {
        return Some("PICTURES none taken: the upscaler (DLSS or FSR) did not run, or what it is given is of a format they do not know".to_owned());
    }
    let folder = lock(&LOG).as_ref().map(|(log, _)| folder_of(log)).unwrap_or_default();
    Some(format!(
        "PICTURES {taken} taken, {} missed so far (the card behind, a list not submitted, or the last ones on their way back); the last {} GB of them are being saved to {} (the corner says how far)",
        MISSED.load(Relaxed),
        gb(),
        folder.display()
    ))
}

/// After the recording's last line is on disk: the pictures kept go to their
/// folder, on the pictures' thread.
pub(crate) fn save() {
    let Some((log, _)) = lock(&LOG).take() else { return };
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
    if !on() {
        return None;
    }
    if SAVING.load(Relaxed) {
        return Some(format!("saving pictures {} %", SAVED.load(Relaxed) * 100 / TO_SAVE.load(Relaxed).max(1)));
    }
    if TAKING.load(Relaxed) {
        return Some(format!("pictures {}", KEPT.load(Relaxed)));
    }
    let done = DONE.load(Relaxed);
    let shown = done != 0 && crate::host::now_ms() < done + DONE_SHOWN_MS;
    shown.then(|| if WHOLE.load(Relaxed) { "pictures saved" } else { "pictures NOT all saved" }.to_owned())
}

/// Whether the corner has something of the pictures' to say while no
/// recording runs (the saving and how it ended): the corner is made anew
/// while it does.
pub(crate) fn corner_busy() -> bool {
    on() && (SAVING.load(Relaxed) || {
        let done = DONE.load(Relaxed);
        done != 0 && crate::host::now_ms() < done + DONE_SHOWN_MS + 500
    })
}

/// Frame `frame` of the recording was shown (its line written).
pub(crate) fn shown(frame: u64) {
    FRAMES.store(frame, Relaxed);
}

/// Lets go of `n` copies; `missed`: pictures lost.
fn gone(n: usize, missed: bool) {
    if n > 0 {
        OUT.fetch_sub(n as u64, Relaxed);
        if missed {
            MISSED.fetch_add(n as u64, Relaxed);
        }
    }
}

/// The copies on lists not yet submitted are given up on (their lists say
/// so when they are reset).
fn clear() {
    lock(&ON_LIST).clear();
    PENDING.store(false, Release);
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

/// A picture's copy on its way back: a read-back buffer and where in it.
struct Taken {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

// SAFETY: a D3D12 resource is free-threaded; the buffer is mapped and read
// on the pictures' thread only once the list that wrote it has run.
unsafe impl Send for Taken {}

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

/// What the submission says of a copy: whether its list was submitted, and
/// then the frame line after it and when (the clock and the seconds since
/// the recording's start).
#[derive(Default)]
struct Sent {
    sent: AtomicBool,
    at: Mutex<Option<(u64, [u16; 7], f64)>>,
}

/// A copy the title list holds until it is reset: then, if the list was
/// submitted, its run is over and the picture goes to be read.
struct OnList {
    taken: Option<Taken>,
    sent: Arc<Sent>,
}

impl Drop for OnList {
    fn drop(&mut self) {
        let Some(taken) = self.taken.take() else { return };
        let at = *self.sent.at.lock().unwrap_or_else(|e| e.into_inner());
        match at.filter(|_| self.sent.sent.load(Acquire)) {
            Some((frame, clock, since)) => {
                if !tell(Told::Ran(Box::new(Job { taken, frame, clock, since }))) {
                    gone(1, true);
                }
            }
            None => gone(1, true),
        }
    }
}

/// Puts `copy` on list `id`, in place of one already there (the list
/// recorded again before it was submitted); past `most` lists the oldest's
/// goes. Whether one was put out.
fn put<T>(on_list: &mut Vec<(usize, T)>, id: usize, copy: T, most: usize) -> bool {
    if let Some((_, old)) = on_list.iter_mut().find(|(l, _)| *l == id) {
        *old = copy;
        return true;
    }
    on_list.push((id, copy));
    if on_list.len() > most {
        on_list.remove(0);
        return true;
    }
    false
}

/// While F2 records with the switch on: on the title's list `title_list`,
/// right before the upscaler, a copy of the title texture `colour` (the
/// colour the upscaler is given, in FidelityFX's resource state `state`), of
/// its `render` size from the corner.
pub(crate) fn take(title_list: This, colour: This, state: u32, render: [u32; 2]) {
    if !TAKING.load(Relaxed) || colour.is_null() {
        return;
    }
    if !CALLS.fetch_add(1, Relaxed).is_multiple_of(every()) {
        return;
    }
    if OUT.load(Relaxed) >= OUT_AT_MOST {
        MISSED.fetch_add(1, Relaxed);
        return;
    }
    let Some(host) = crate::host::host() else { return };
    crate::list::with_state(title_list, |list, _state| {
        // (Named as the upscaler names it, a read of a shader's.)
        let Some(texture) = crate::dlss::input_resource(list, colour) else { return };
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
        // The layout the texture is in here: the list's own barriers of it
        // applied to the layouts the lists before left it in, or else the
        // layout of the state the title says it hands it in.
        let layout = crate::resource::host_side(colour)
            .and_then(|(copy, _)| list.layout_now(&copy))
            .unwrap_or_else(|| crate::barriers::state_layout(crate::fsr::legacy_state(state)));
        if layout == crate::barriers::LAYOUT_UNDEFINED {
            return;
        }
        let Some(taken) = free_one(size, desc.Format.0).or_else(|| made(&host.device, &desc, size)) else {
            return;
        };
        let around = (!crate::barriers::holds(layout, crate::barriers::ACCESS_COPY_SOURCE))
            .then(|| crate::barriers::around(texture, [0; 6], layout, crate::barriers::ACCESS_COPY_SOURCE));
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
        // SAFETY: an open list; the texture, live, taken to the copy's
        // layout and back where its layout does not hold the copy's read;
        // the read-back buffer, in the copy destination's state for good,
        // which the list holds till it is reset.
        unsafe {
            if let Some([there, _]) = &around {
                crate::barriers::record_textures(&list.list, std::slice::from_ref(there));
            }
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&area));
            if let Some([_, back]) = &around {
                crate::barriers::record_textures(&list.list, std::slice::from_ref(back));
            }
        }
        OUT.fetch_add(1, Relaxed);
        TAKEN.fetch_add(1, Relaxed);
        let sent = Arc::new(Sent::default());
        list.hold(Box::new(OnList { taken: Some(taken), sent: sent.clone() }));
        let mut on_list = lock(&ON_LIST);
        // The list the submission will name ([`submitted`] looks the copy up
        // by it): with list calls written down (`CMAC_DEFER_LISTS`), the list
        // of ours the title's calls are translated into, not the title's;
        // the title's own otherwise. As frame generation's inputs are keyed
        // in larpcity/larp #3863 and vodka a6ec222 (`crate::dlssfg`); ours
        // for the F2 pictures (2026-12-10).
        let put_out = put(&mut on_list, crate::list::submitted_as(title_list) as usize, sent, ON_LISTS_AT_MOST);
        PENDING.store(true, Release);
        drop(on_list);
        if put_out {
            // (Its list gives the copy up when it is reset: counted there.)
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::debug!("F2 pictures: a copy's list was recorded again or left unsubmitted (said once)");
            }
        }
    });
}

/// The title submits `lists`, in this order: the copies on them are
/// pictures of the frame shown next.
pub(crate) fn submitted(lists: &[This]) {
    if !PENDING.load(Acquire) {
        return;
    }
    let mut on_list = lock(&ON_LIST);
    let mut found = Vec::new();
    on_list.retain(|(l, sent)| {
        let here = lists.iter().any(|&t| t as usize == *l);
        if here {
            found.push(sent.clone());
        }
        !here
    });
    PENDING.store(!on_list.is_empty(), Release);
    drop(on_list);
    if found.is_empty() {
        return;
    }
    let since = lock(&LOG).as_ref().map_or(0.0, |(_, began)| began.elapsed().as_secs_f64());
    let at = (FRAMES.load(Relaxed) + 1, super::record::clock(), since);
    for sent in found {
        *sent.at.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
        sent.sent.store(true, Release);
    }
}

struct Job {
    taken: Taken,
    frame: u64,
    clock: [u16; 7],
    since: f64,
}

enum Told {
    Ran(Box<Job>),
    /// The recording into this file stopped.
    Save(PathBuf),
}

fn tell(what: Told) -> bool {
    static THREAD: OnceLock<Option<Mutex<mpsc::Sender<Told>>>> = OnceLock::new();
    THREAD
        .get_or_init(|| {
            let (to, from) = mpsc::channel();
            std::thread::Builder::new().name("F2 pictures".into()).spawn(move || keep(&from)).ok().map(|_| Mutex::new(to))
        })
        .as_ref()
        .is_some_and(|to| to.lock().unwrap_or_else(|e| e.into_inner()).send(what).is_ok())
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
}

fn keep(from: &mpsc::Receiver<Told>) {
    let room = usize::try_from(gb() << 30).unwrap_or(usize::MAX);
    let mut look = Look::new();
    let mut kept: VecDeque<Picture> = VecDeque::new();
    while let Ok(told) = from.recv() {
        match told {
            Told::Ran(job) => {
                let picture = read(*job, &mut look);
                gone(1, picture.is_none());
                let Some(picture) = picture else { continue };
                kept.push_back(picture);
                make_room(&mut kept, room, short());
                KEPT.store(kept.len(), Relaxed);
            }
            Told::Save(log) => {
                lock(&FREE).clear();
                look = Look::new();
                WHOLE.store(save_all(std::mem::take(&mut kept), &log), Relaxed);
                KEPT.store(0, Relaxed);
                DONE.store(crate::host::now_ms().max(1), Relaxed);
                SAVING.store(false, Relaxed);
            }
        }
    }
}

/// Whether the PC is short of memory.
fn short() -> bool {
    let (total, used) = super::specs::ram_now();
    total != 0 && total.saturating_sub(used) < 4 << 30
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
    let f = job.taken.footprint.Footprint;
    let (width, height, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
    let pixel = pixel(f.Format.0)?;
    let mut data = std::ptr::null_mut();
    // SAFETY: the list that copied into the buffer has run; the mapping
    // spans the footprint's rows (the last one without its padding).
    let (rgb, exposure, odd) = unsafe {
        job.taken.buffer.Map(0, None, Some(&mut data)).ok()?;
        let at = data.cast::<u8>().add(job.taken.footprint.Offset as usize);
        let rows = std::slice::from_raw_parts(at, pitch * (height - 1) + width * pixel.bytes());
        let made = look.picture(rows, [width, height, pitch], pixel);
        job.taken.buffer.Unmap(0, None);
        made
    };
    freed(job.taken);
    Some(Picture { frame: job.frame, clock: job.clock, since: job.since, width: f.Width, height: f.Height, rgb, exposure, odd })
}

/// How float pictures are made 8-bit: one exposure for the recording,
/// measured on its first picture that is not black.
struct Look {
    fixed: Option<f32>,
    /// 8-bit sRGB of each half (by its bits), for the exposure of these bits.
    table: Vec<u8>,
    table_for: Option<u32>,
}

impl Look {
    fn new() -> Self {
        Look { fixed: fixed_exposure(), table: Vec::new(), table_for: None }
    }

    /// A picture's 8-bit RGB from `rows` of `[width, height, pitch]`, the
    /// exposure it was made with (0: not floats), and how many of its texels
    /// are no number or infinite.
    fn picture(&mut self, rows: &[u8], [width, height, pitch]: [usize; 3], pixel: Pixel) -> (Vec<u8>, f32, u32) {
        let bytes = pixel.bytes();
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
        let mut odd = 0;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for p in rows[y * pitch..][..width * bytes].chunks_exact(bytes) {
                if !pixel.float() {
                    rgb.extend(plain(pixel, p));
                    continue;
                }
                let h = halves(pixel, p);
                if h.iter().any(|h| h & 0x7c00 == 0x7c00) {
                    odd += 1;
                    rgb.extend(ODD);
                } else {
                    rgb.extend(h.map(|h| table[usize::from(h)]));
                }
            }
        }
        (rgb, exposure, odd)
    }

    fn exposure(&mut self, rows: &[u8], shape: [usize; 3], pixel: Pixel) -> f32 {
        if let Some(fixed) = self.fixed {
            return fixed;
        }
        match measured(rows, shape, pixel) {
            Some(e) => {
                self.fixed = Some(e);
                e
            }
            // (Black, or nearly: as it is.)
            None => 1.0,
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

/// The clock a line of the recording begins with (`02:53:19.695 ...`), on
/// the day of `day` (its year, month and day are kept).
fn clock_of(line: &str, day: [u16; 7]) -> Option<[u16; 7]> {
    let stamp = line.split_whitespace().next()?;
    let (hms, ms) = stamp.split_once('.')?;
    let mut parts = hms.split(':').map(|p| p.parse::<u16>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || ms.len() != 3 {
        return None;
    }
    Some([day[0], day[1], day[2], h, m, s, ms.parse().ok()?])
}

/// `02-53-19.695_f000123.png`: its frame's line's clock, and the frame.
fn file_name(clock: [u16; 7], frame: u64) -> String {
    format!("{:02}-{:02}-{:02}.{:03}_f{frame:06}.png", clock[3], clock[4], clock[5], clock[6])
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

/// The pictures' names: each by its frame's line in the recording (its
/// clock), or by the clock its list was submitted at where the recording
/// has no line of its frame.
fn names(kept: &VecDeque<Picture>, log: &str) -> Vec<String> {
    let at: HashMap<u64, &str> = log.lines().filter_map(|l| Some((frame_of(l)?, l))).collect();
    kept.iter()
        .map(|p| {
            let clock = at.get(&p.frame).and_then(|l| clock_of(l, p.clock)).unwrap_or(p.clock);
            file_name(clock, p.frame)
        })
        .collect()
}

fn listed(kept: &VecDeque<Picture>, names: &[String]) -> String {
    let mut out = String::from("file,frame,clock,seconds since the start,exposure,texels no number or infinite,kind\n");
    for (p, name) in kept.iter().zip(names) {
        let exposure = if p.exposure > 0.0 { format!("{}", p.exposure) } else { String::new() };
        let _ = writeln!(
            out,
            "{name},{},{},{:.3},{exposure},{},given the upscaler",
            p.frame,
            clock_text(p.clock),
            p.since,
            p.odd
        );
    }
    out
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
/// space plays them at the pace they were taken) with the recording's lines
/// around each one's frame. A click on the picture shows its texels as they
/// are (one to a screen pixel, scrolled), and again fits it to the window.
fn flipbook(title: &str, kept: &VecDeque<Picture>, names: &[String], log: &str) -> String {
    let frames: Vec<u64> = kept.iter().map(|p| p.frame).collect();
    let (lines, at) = lines_of(log, &frames);
    let mut out = String::from("<!doctype html>\n<meta charset=\"utf-8\">\n<title>");
    out.push_str(&title.replace('&', "&amp;").replace('<', "&lt;"));
    out.push_str(FLIPBOOK_HEAD);
    out.push_str("const LINES=[");
    for line in &lines {
        out.push_str(&js(line));
        out.push_str(",\n");
    }
    out.push_str("];\nconst PICS=[");
    for ((p, at), name) in kept.iter().zip(&at).zip(names) {
        let at = at.map_or(-1, |n| n as i64);
        let _ = writeln!(out, "[{},{:.3},{at}],", js(name), p.since);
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

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = zlib_rs::crc32::crc32(0, &png[start..]);
    png.extend(crc.to_be_bytes());
}

/// An 8-bit RGB picture as a PNG file's bytes (each row filtered by the
/// row above it).
fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = width as usize * 3;
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for y in 0..height as usize {
        let line = &rgb[y * row..][..row];
        if y == 0 {
            raw.push(0);
            raw.extend_from_slice(line);
        } else {
            raw.push(2);
            let above = &rgb[(y - 1) * row..][..row];
            raw.extend(line.iter().zip(above).map(|(a, b)| a.wrapping_sub(*b)));
        }
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (idat, _) = zlib_rs::compress_slice(&mut compressed, &raw, zlib_rs::DeflateConfig::new(4));
    chunk(&mut png, b"IDAT", idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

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
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let names = names(&kept, &text);
    write("pictures.csv", listed(&kept, &names).as_bytes());
    let title = log.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    write("flipbook.html", flipbook(&title, &kept, &names, &text).as_bytes());
    drop(text);
    let total = kept.len();
    let pictures = Mutex::new(kept.into_iter().zip(names));
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
                // SAFETY: this thread's own priority.
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
                loop {
                    let next = pictures.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((p, name)) = next else { return };
                    if let Err(e) = std::fs::write(folder.join(&name), png(p.width, p.height, &p.rgb))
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

    #[test]
    fn a_fixed_exposure_is_a_positive_finite_number() {
        assert_eq!(exposure_of(Some(" 0.15 ")), Some(0.15));
        assert_eq!(exposure_of(None), None);
        for bad in ["", "0", "-1", "inf", "NaN", "bright"] {
            assert_eq!(exposure_of(Some(bad)), None, "{bad}");
        }
    }

    fn picture(frame: u64, bytes: usize) -> Picture {
        Picture {
            frame,
            clock: [2026, 12, 3, 2, 53, 19, 695 + frame as u16],
            since: frame as f64 / 60.0,
            width: 1,
            height: 1,
            rgb: vec![0; bytes],
            exposure: 0.5,
            odd: 0,
        }
    }

    #[test]
    fn the_switches_read_whole_numbers_above_zero() {
        assert_eq!(number(None, 4), 4);
        assert_eq!(number(Some(" 3 "), 4), 3);
        assert_eq!(number(Some("0"), 4), 4);
        assert_eq!(number(Some("x"), 1), 1);
    }

    #[test]
    fn a_picture_is_named_by_its_frames_line() {
        assert_eq!(file_name([2026, 12, 3, 2, 53, 19, 695], 123), "02-53-19.695_f000123.png");
        assert_eq!(file_name([2026, 12, 3, 23, 5, 9, 7], 1_234_567), "23-05-09.007_f1234567.png");
        assert_eq!(clock_text([2026, 12, 3, 2, 53, 19, 5]), "02:53:19.005");
        let day = [2026, 12, 3, 0, 0, 0, 0];
        assert_eq!(clock_of("02:53:19.712 +00:00.0  frame 2 16.6 ms", day), Some([2026, 12, 3, 2, 53, 19, 712]));
        assert_eq!(clock_of("Mudskipper recording", day), None);
        let log = Path::new(r"C:\x\recordings\recording-2026-12-03-025316.txt");
        assert_eq!(folder_of(log), Path::new(r"C:\x\recordings\recording-2026-12-03-025316-pictures"));
        // By the line's clock where there is one, else by the submission's.
        let kept: VecDeque<Picture> = [picture(2, 3), picture(9, 3)].into();
        let names = names(&kept, "02:53:20.001 +00:00.0  frame 2 16.6 ms | card\n");
        assert_eq!(names, ["02-53-20.001_f000002.png", "02-53-19.704_f000009.png"]);
    }

    #[test]
    fn halves_go_both_ways() {
        for v in [0.0f32, 1.0, 0.5, 2.0, 0.18, 1000.0, 65504.0, SMALLEST_NORMAL, 1e-6, -3.0] {
            let back = from_half(to_half(v));
            assert!((back - v).abs() <= v.abs() / 512.0 + 1e-7, "{v} came back {back}");
        }
        assert_eq!(to_half(1.0), 0x3c00);
        assert_eq!(to_half(1e6), 0x7bff);
        assert_eq!(to_half(f32::INFINITY), 0x7c00);
        assert!(from_half(0x7e00).is_nan());
    }

    #[test]
    fn small_floats_read_as_halves() {
        assert_eq!(small(15 << 6, 6), 0x3c00);
        assert_eq!(small(15 << 5, 5), 0x3c00);
        let v = (15u32 << 6) | ((16u32 << 6) << 11) | ((14u32 << 5) << 22);
        assert_eq!(halves(Pixel::R11G11B10, &v.to_le_bytes()).map(from_half), [1.0, 2.0, 0.5]);
        let v = 256u32 | (128 << 9) | (16 << 27);
        assert_eq!(halves(Pixel::Rgb9E5, &v.to_le_bytes()).map(from_half), [1.0, 0.5, 0.0]);
    }

    #[test]
    fn the_formats_known() {
        assert_eq!(pixel(10), Some(Pixel::F16));
        assert_eq!(pixel(26), Some(Pixel::R11G11B10));
        assert_eq!(pixel(87), Some(Pixel::Bgra8));
        assert_eq!(pixel(45), None);
        let v: u32 = 1023 | (511 << 10);
        assert_eq!(plain(Pixel::Rgb10A2, &v.to_le_bytes()), [255, 127, 0]);
        assert_eq!(plain(Pixel::Bgra8, &[1, 2, 3, 4]), [3, 2, 1]);
    }

    #[test]
    fn the_curve_climbs_from_black_to_white() {
        let table = tone_table(1.0);
        assert_eq!(table[usize::from(to_half(0.0))], 0);
        assert_eq!(table[usize::from(to_half(1e4))], 255);
        let grey = table[usize::from(to_half(0.18))];
        assert!((120..=160).contains(&grey), "{grey}");
        let mut last = 0;
        for h in 0..0x7c00u16 {
            assert!(table[usize::from(h)] >= last, "at {h:#x}");
            last = table[usize::from(h)];
        }
    }

    /// Rows of half texels (RGBA), all of `value`.
    fn rows(width: usize, height: usize, value: f32) -> Vec<u8> {
        let texel: Vec<u8> = [value, value, value, 1.0].iter().flat_map(|v| to_half(*v).to_le_bytes()).collect();
        texel.repeat(width * height)
    }

    #[test]
    fn the_exposure_is_measured_once_and_stays() {
        let (w, h) = (32, 16);
        let bright = rows(w, h, 4.0);
        let mut look = Look::new();
        let (_, black, _) = look.picture(&rows(w, h, 0.0), [w, h, w * 8], Pixel::F16);
        assert_eq!(black, 1.0);
        let (rgb, first, odd) = look.picture(&bright, [w, h, w * 8], Pixel::F16);
        assert!((first * 4.0 - MID_GREY).abs() < 1e-3, "{first}");
        assert_eq!((rgb.len(), odd), (w * h * 3, 0));
        let (_, later, _) = look.picture(&rows(w, h, 0.25), [w, h, w * 8], Pixel::F16);
        assert_eq!(later, first);
    }

    #[test]
    fn texels_of_no_number_show_magenta() {
        let (w, h) = (4, 2);
        let mut bytes = rows(w, h, 0.5);
        bytes[8..10].copy_from_slice(&0x7e00u16.to_le_bytes());
        let (rgb, _, odd) = Look::new().picture(&bytes, [w, h, w * 8], Pixel::F16);
        assert_eq!(odd, 1);
        assert_eq!(rgb[3..6], ODD);
        assert_ne!(rgb[0..3], ODD);
    }

    #[test]
    fn copies_on_lists_move_as_the_lists_go() {
        let mut on_list = Vec::new();
        assert!(!put(&mut on_list, 7, 1, 2));
        assert!(!put(&mut on_list, 8, 2, 2));
        assert!(put(&mut on_list, 7, 3, 2));
        assert!(put(&mut on_list, 9, 4, 2));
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
        let names = vec![file_name(kept[0].clock, 3)];
        let csv = listed(&kept, &names);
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
        let kept: VecDeque<Picture> = [picture(2, 3)].into();
        let names = names(&kept, log);
        let page = flipbook("rec<1>.txt", &kept, &names, log);
        assert!(page.contains("const PICS=[[\"02-53-19.712_f000002.png\",0.033,3],"));
        assert!(page.contains("<title>rec&lt;1>.txt</title>"));
        assert!(!page.contains("rec<1>"));
    }

    #[test]
    fn strings_are_safe_in_the_script() {
        assert_eq!(js(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(js("</script>"), "\"\\u003c/script>\"");
        assert_eq!(js("a\tb"), "\"a\\u0009b\"");
    }

    #[test]
    fn a_png_has_its_header_and_rows() {
        let png = png(2, 2, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 2);
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }
}
