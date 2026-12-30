//! Capture of slide inputs for the offline shader test (interfaces §1.18, L27).
//!
//! `CMAC_AMD_MUDVISION_CAPTURE=N` (with the master on) writes the slide inputs of the next N real frames to the
//! run's capture folder, through a read-back copy of each input recorded on the slide's own list (the same
//! method as GDFG's shots, `gdfg.rs` `read_back`, copied here since that one is private to `gdfg.rs`):
//! N's HUD-less and final pictures, N's GDFG stash, N+1's motion and depth (Mud-Vision's copies), and each
//! slide's root constants. Off (the default, any non-AMD card, the master off): [`wanted`] is false and
//! nothing is made or recorded.
//!
//! Caller order (the present side, L16), for a slide of frame `n`:
//! 1. `if capture::wanted() { capture::record(device, list, n, &sources, &slide) }` on the slide's list, after
//!    the slide pass (the inputs are read, never written; each is put back to the state it was given in);
//! 2. after the list's `Signal` has returned: `capture::sent(fence, value)`;
//! 3. once per present (or pacer turn): `capture::poll()`; finished frames are written on a thread of their own.
//!
//! [`reset`] (chain remake, generator change) lets go of what is not yet sent.
//!
//! **File layout** (pure, [`frame_dir`], [`picture_file`], [`slide_file`], [`about_json`]):
//! `<root>/mudvision-<unix ms>/frame-<id, 8 digits>/` holding
//! - `n-hudless.raw`, `n-final.raw`, `n-stash.raw`, `n1-motion.raw`, `n1-depth.raw`: rows packed tight
//!   (`width × bytes_per_pixel`, top row first) when the format's size is known, else the copy's own row
//!   pitch (said in `about.json` as `row_bytes`);
//! - `slide-<k>.bin`: slide k's root constants as little-endian 32-bit words, in `common.hlsl`'s order;
//! - `about.json`: frame id, every picture's file, width, height, DXGI format number, row bytes and size, and
//!   each slide's k, a, mode and file.
//!
//! `<root>` is `CMAC_CAPTURE`'s folder when set, else `%LOCALAPPDATA%\mudskipper\captures`. Event 1020
//! (`frames_written`, `bytes`) after each frame written. The read-back buffers live in system memory (the
//! READBACK heap), so they are not counted as card memory.
//!
//! The offline harness (not shipped) reads a frame folder, binds the pictures as `common.hlsl`'s t0-t5, the
//! constants as b0, runs `slide::SOURCE` through `dxc` on WARP or the card, and compares slide k against the
//! real N+1's picture of the next frame folder.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::frame::FrameId;

/// One slide input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
    NHudless,
    NFinal,
    NStash,
    NextMotion,
    NextDepth,
}

impl Input {
    pub(crate) const ALL: [Input; 5] = [Input::NHudless, Input::NFinal, Input::NStash, Input::NextMotion, Input::NextDepth];

    /// The input's name in the layout (`about.json` and the file's stem).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Input::NHudless => "n-hudless",
            Input::NFinal => "n-final",
            Input::NStash => "n-stash",
            Input::NextMotion => "n1-motion",
            Input::NextDepth => "n1-depth",
        }
    }
}

/// The resources a slide read, each with the state it is in on the list (left in it after).
#[derive(Default)]
pub(crate) struct Sources<'a> {
    pub n_hudless: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub n_final: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub n_stash: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub next_motion: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
    pub next_depth: Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)>,
}

impl<'a> Sources<'a> {
    fn get(&self, i: Input) -> Option<(&'a ID3D12Resource, D3D12_RESOURCE_STATES)> {
        match i {
            Input::NHudless => self.n_hudless,
            Input::NFinal => self.n_final,
            Input::NStash => self.n_stash,
            Input::NextMotion => self.next_motion,
            Input::NextDepth => self.next_depth,
        }
    }
}

/// One slide's constants (the root constants exactly as the slide pass set them).
pub(crate) struct Slide<'a> {
    pub k: u8,
    pub a: f32,
    pub mode: u32,
    pub constants: &'a [u32],
}

/// A slide's record in `about.json`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SlideRecord {
    pub k: u8,
    pub a: f32,
    pub mode: u32,
    pub constants: Vec<u32>,
}

/// A picture's record in `about.json`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PictureRecord {
    pub input: Input,
    pub width: u32,
    pub height: u32,
    pub format: i32,
    /// Bytes a row in the file.
    pub row_bytes: u32,
    pub bytes: u64,
}

/// The frame's folder under the run's folder.
pub(crate) fn frame_dir(run: &Path, n: FrameId) -> PathBuf {
    run.join(format!("frame-{:08}", n.0))
}

/// The picture's file name.
pub(crate) fn picture_file(i: Input) -> String {
    format!("{}.raw", i.name())
}

/// Slide k's constants file name.
pub(crate) fn slide_file(k: u8) -> String {
    format!("slide-{k}.bin")
}

/// The run's folder under `root`: `mudvision-<unix ms>`.
pub(crate) fn run_dir(root: &Path, unix_ms: u128) -> PathBuf {
    root.join(format!("mudvision-{unix_ms}"))
}

/// Bytes a pixel of `format` in a copy's rows; None when not known here (the rows are then kept as copied).
/// For a depth-stencil format, plane 0 (depth) is what subresource 0's copy holds.
pub(crate) fn bytes_per_pixel(format: DXGI_FORMAT) -> Option<u32> {
    Some(match format {
        DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_UINT => 16,
        DXGI_FORMAT_R16G16B16A16_FLOAT
        | DXGI_FORMAT_R16G16B16A16_TYPELESS
        | DXGI_FORMAT_R16G16B16A16_UNORM
        | DXGI_FORMAT_R16G16B16A16_UINT
        | DXGI_FORMAT_R16G16B16A16_SNORM
        | DXGI_FORMAT_R32G32_FLOAT
        | DXGI_FORMAT_R32G32_TYPELESS
        | DXGI_FORMAT_R32G32_UINT
        | DXGI_FORMAT_R32G8X24_TYPELESS
        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
        | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => 8,
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        | DXGI_FORMAT_R8G8B8A8_TYPELESS
        | DXGI_FORMAT_R8G8B8A8_UINT
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        | DXGI_FORMAT_B8G8R8A8_TYPELESS
        | DXGI_FORMAT_B8G8R8X8_UNORM
        | DXGI_FORMAT_R10G10B10A2_UNORM
        | DXGI_FORMAT_R10G10B10A2_TYPELESS
        | DXGI_FORMAT_R11G11B10_FLOAT
        | DXGI_FORMAT_R16G16_FLOAT
        | DXGI_FORMAT_R16G16_TYPELESS
        | DXGI_FORMAT_R16G16_UNORM
        | DXGI_FORMAT_R16G16_SNORM
        | DXGI_FORMAT_R32_FLOAT
        | DXGI_FORMAT_R32_TYPELESS
        | DXGI_FORMAT_R32_UINT
        | DXGI_FORMAT_D32_FLOAT
        | DXGI_FORMAT_R24G8_TYPELESS
        | DXGI_FORMAT_D24_UNORM_S8_UINT
        | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => 4,
        DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R8G8_UNORM => 2,
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_R8_TYPELESS | DXGI_FORMAT_R8_UINT => 1,
        _ => return None,
    })
}

/// The copy's rows (`pitch` bytes apart) packed tight to `width × bpp` each; with `bpp` None, the rows as
/// they are (the last row cut to what it holds). Returns the bytes and the row length in them.
pub(crate) fn pack_rows(rows: &[u8], pitch: usize, width: usize, height: usize, bpp: Option<u32>) -> (Vec<u8>, usize) {
    let row = bpp.map_or(pitch, |b| (width * b as usize).min(pitch));
    let mut out = Vec::with_capacity(row * height);
    for y in 0..height {
        let start = y * pitch;
        let end = (start + row).min(rows.len());
        if start >= end {
            break;
        }
        out.extend_from_slice(&rows[start..end]);
    }
    (out, row)
}

/// `about.json` of a frame folder (hand-written JSON; the crate has no serde).
pub(crate) fn about_json(n: FrameId, pictures: &[PictureRecord], slides: &[SlideRecord]) -> String {
    let mut s = format!("{{\n  \"frame\": {},\n  \"pictures\": [", n.0);
    for (i, p) in pictures.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            "\n    {{\"input\": \"{}\", \"file\": \"{}\", \"width\": {}, \"height\": {}, \"dxgi_format\": {}, \"row_bytes\": {}, \"bytes\": {}}}",
            p.input.name(),
            picture_file(p.input),
            p.width,
            p.height,
            p.format,
            p.row_bytes,
            p.bytes
        ));
    }
    s.push_str("\n  ],\n  \"slides\": [");
    for (i, sl) in slides.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        // (A non-finite `a` is written as null: JSON has no NaN.)
        let a = if sl.a.is_finite() { format!("{}", sl.a) } else { "null".to_owned() };
        s.push_str(&format!(
            "\n    {{\"k\": {}, \"a\": {}, \"mode\": {}, \"file\": \"{}\", \"dwords\": {}}}",
            sl.k,
            a,
            sl.mode,
            slide_file(sl.k),
            sl.constants.len()
        ));
    }
    s.push_str("\n  ]\n}\n");
    s
}

/// The constants as little-endian bytes.
pub(crate) fn constant_bytes(c: &[u32]) -> Vec<u8> {
    c.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Whether frame `n` starts a new capture (a frame not yet taken) with `taken` of `asked` done.
/// Pure: a frame already taken keeps taking its slides; a new one only while frames are left.
pub(crate) fn takes(last: Option<FrameId>, n: FrameId, taken: u32, asked: u32) -> Take {
    if last == Some(n) {
        Take::SameFrame
    } else if taken < asked {
        Take::NewFrame
    } else {
        Take::Done
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Take {
    NewFrame,
    SameFrame,
    Done,
}

// ---- state ----

/// A read-back copy waiting for its list.
struct Picture {
    input: Input,
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

/// One frame's capture, from its first slide's record until written.
struct Pending {
    n: FrameId,
    dir: PathBuf,
    pictures: Vec<Picture>,
    slides: Vec<SlideRecord>,
    /// The fence value after the last list that wrote into it.
    done: Option<(ID3D12Fence, u64)>,
    /// A list recorded into it is waiting for its `sent`.
    unsent: bool,
    since: Instant,
}

#[derive(Default)]
struct State {
    run: Option<PathBuf>,
    taken: u32,
    last: Option<FrameId>,
    pending: Vec<Pending>,
    dropped: u32,
}

static STATE: Mutex<State> = Mutex::new(State { run: None, taken: 0, last: None, pending: Vec::new(), dropped: 0 });
/// Frames written and their bytes (for 1020), across the run.
static WRITTEN: Mutex<(u64, u64)> = Mutex::new((0, 0));

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A list unsent this long, or a fence unreached this long, lets its frame go (nothing written).
const GIVE_UP: Duration = Duration::from_secs(10);
/// How long the latest frame taken stays open to its later slides' constants (a frame's slides all fall
/// within one real frame, well under this).
const OPEN_FOR: Duration = Duration::from_millis(250);

/// Whether a slide's inputs are to be captured now: Mud-Vision on, CAPTURE asked, frames left (or the
/// frame being taken still open). One lock only when the switch is set; off it is two loads.
pub(crate) fn wanted() -> bool {
    let asked = super::config().capture;
    if asked == 0 || !super::on() {
        return false;
    }
    let s = state();
    s.taken < asked || s.last.is_some()
}

/// The folder captures go under.
fn root() -> PathBuf {
    if let Some(f) = crate::capture::folder() {
        return f.clone();
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("mudskipper").join("captures")
}

/// Records the read-back copies of slide `slide` of frame `n` on `list` (the first slide of a frame copies the
/// pictures; later slides add their constants only). False: nothing recorded (off, frames done, or no copy
/// could be made). Each source is put back to its state on `list`.
pub(crate) fn record(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, n: FrameId, src: &Sources, slide: &Slide) -> bool {
    let asked = super::config().capture;
    if asked == 0 || !super::on() {
        return false;
    }
    let mut s = state();
    let take = takes(s.last, n, s.taken, asked);
    let record = SlideRecord { k: slide.k, a: slide.a, mode: slide.mode, constants: slide.constants.to_vec() };
    match take {
        Take::Done => false,
        Take::SameFrame => {
            let Some(p) = s.pending.iter_mut().rev().find(|p| p.n == n) else {
                return false;
            };
            p.slides.retain(|r| r.k != slide.k);
            p.slides.push(record);
            true
        }
        Take::NewFrame => {
            let run = s.run.get_or_insert_with(|| {
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                run_dir(&root(), ms)
            });
            let dir = frame_dir(run, n);
            let pictures = copy_out(device, list, src);
            if pictures.is_empty() {
                return false;
            }
            s.taken += 1;
            // (The last frame asked closes the window once its slides are in: `last` stays until a new frame.)
            s.last = Some(n);
            s.pending.push(Pending { n, dir, pictures, slides: vec![record], done: None, unsent: true, since: Instant::now() });
            true
        }
    }
}

/// The read-back copies of every given source, recorded on `list`, with the barriers to COPY_SOURCE and back.
fn copy_out(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, src: &Sources) -> Vec<Picture> {
    let mut there = Vec::new();
    let mut back = Vec::new();
    let mut chosen = Vec::new();
    for i in Input::ALL {
        let Some((res, state)) = src.get(i) else {
            continue;
        };
        // SAFETY: a live resource's description.
        let desc = unsafe { res.GetDesc() };
        // (A multi-sampled texture cannot be copied to a buffer; none of the slide's inputs is one.)
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count > 1 {
            continue;
        }
        if state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 == 0 {
            there.push(crate::host::transition(res, state, D3D12_RESOURCE_STATE_COPY_SOURCE));
            back.push(crate::host::transition(res, D3D12_RESOURCE_STATE_COPY_SOURCE, state));
        }
        chosen.push((i, res, desc));
    }
    if chosen.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    // SAFETY: an open list; barriers naming live resources in the states the caller gave.
    unsafe {
        if !there.is_empty() {
            list.ResourceBarrier(&there);
        }
    }
    for (input, res, desc) in chosen {
        if let Some((buffer, footprint)) = read_back(device, list, res, &desc) {
            out.push(Picture { input, buffer, footprint });
        }
    }
    // SAFETY: as above.
    unsafe {
        if !back.is_empty() {
            list.ResourceBarrier(&back);
        }
    }
    out
}

/// A copy of subresource 0 of `texture` (in the copy-source state) recorded on `list` into a readback buffer
/// of its own, and the rows' layout there (as `gdfg.rs` `read_back`).
fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    desc: &D3D12_RESOURCE_DESC,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: a live texture's layout; a plain creation; an open list and locations naming live resources.
    unsafe {
        device.GetCopyableFootprints(desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
        if total == 0 || total == u64::MAX {
            return None;
        }
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: total,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint))
    }
}

/// The list holding the copies recorded since the last `sent` has been sent: its `Signal(fence, value)` call
/// has returned.
pub(crate) fn sent(fence: &ID3D12Fence, value: u64) {
    let mut s = state();
    for p in s.pending.iter_mut().filter(|p| p.unsent) {
        p.unsent = false;
        p.done = Some((fence.clone(), value));
    }
}

/// Writes every frame whose lists have run (on a thread of its own); lets go of frames stuck past
/// [`GIVE_UP`]. Cheap when nothing is pending.
pub(crate) fn poll() {
    let mut s = state();
    if s.pending.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut ready = Vec::new();
    let mut i = 0;
    while i < s.pending.len() {
        let p = &s.pending[i];
        // SAFETY: a live fence's completed value.
        let ran = !p.unsent && p.done.as_ref().is_some_and(|(f, v)| unsafe { f.GetCompletedValue() } >= *v);
        // (The latest frame taken stays open a little while to its later slides' constants.)
        let open = s.last == Some(p.n) && now.duration_since(p.since) < OPEN_FOR;
        if ran && !open {
            ready.push(s.pending.remove(i));
        } else if now.duration_since(p.since) > GIVE_UP {
            let p = s.pending.remove(i);
            s.dropped += 1;
            tracing::warn!(frame = p.n.0, unsent = p.unsent, "Mud-Vision capture: a frame's copies never ran; not written");
        } else {
            i += 1;
        }
    }
    // All frames asked are taken and written (or let go): nothing more is wanted.
    if s.taken >= super::config().capture && s.pending.is_empty() {
        s.last = None;
    }
    drop(s);
    for p in ready {
        std::thread::Builder::new()
            .name("mudvision-capture".to_owned())
            .spawn(move || write_frame(p))
            .ok();
    }
}

/// Lets go of every frame not yet sent (chain remake, generator change): their lists will not run.
pub(crate) fn reset() {
    let mut s = state();
    s.pending.retain(|p| !p.unsent);
    s.last = None;
}

/// Maps the read-back buffers (their list has run) and writes the frame folder; emits 1020.
fn write_frame(p: Pending) {
    if let Err(e) = std::fs::create_dir_all(&p.dir) {
        tracing::warn!(error = %e, folder = %p.dir.display(), "Mud-Vision capture: no folder");
        return;
    }
    let mut records = Vec::new();
    let mut bytes = 0u64;
    for pic in &p.pictures {
        let f = pic.footprint.Footprint;
        let (w, h, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
        if w == 0 || h == 0 || pitch == 0 {
            continue;
        }
        let len = pitch * h;
        let mut data = std::ptr::null_mut();
        // SAFETY: a readback buffer of the footprint's rows, written by a list that has run; read within its
        // size (the footprint's `h` rows of `pitch` bytes start at offset 0).
        let rows = unsafe {
            if pic.buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len }), Some(&mut data)).is_err() || data.is_null() {
                continue;
            }
            let rows = std::slice::from_raw_parts(data.cast::<u8>(), len).to_vec();
            pic.buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            rows
        };
        let (packed, row) = pack_rows(&rows, pitch, w, h, bytes_per_pixel(f.Format));
        let path = p.dir.join(picture_file(pic.input));
        if let Err(e) = std::fs::write(&path, &packed) {
            tracing::warn!(error = %e, path = %path.display(), "Mud-Vision capture: a picture not saved");
            continue;
        }
        bytes += packed.len() as u64;
        records.push(PictureRecord {
            input: pic.input,
            width: w as u32,
            height: h as u32,
            format: f.Format.0,
            row_bytes: row as u32,
            bytes: packed.len() as u64,
        });
    }
    for sl in &p.slides {
        let b = constant_bytes(&sl.constants);
        if std::fs::write(p.dir.join(slide_file(sl.k)), &b).is_ok() {
            bytes += b.len() as u64;
        }
    }
    let about = about_json(p.n, &records, &p.slides);
    let _ = std::fs::write(p.dir.join("about.json"), &about);
    let (frames, total) = {
        let mut w = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        w.0 += 1;
        w.1 += bytes;
        *w
    };
    tracing::info!(folder = %p.dir.display(), pictures = records.len(), slides = p.slides.len(), bytes, "Mud-Vision capture: a frame's slide inputs written");
    super::events::emit(super::events::CAPTURE, 0, [frames, total, 0, 0]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_names() {
        let run = run_dir(Path::new("root"), 1234);
        assert_eq!(run, Path::new("root").join("mudvision-1234"));
        assert_eq!(frame_dir(&run, FrameId(42)), run.join("frame-00000042"));
        let files: Vec<_> = Input::ALL.iter().map(|&i| picture_file(i)).collect();
        assert_eq!(files, ["n-hudless.raw", "n-final.raw", "n-stash.raw", "n1-motion.raw", "n1-depth.raw"]);
        assert_eq!(slide_file(3), "slide-3.bin");
    }

    #[test]
    fn rows_packed_tight() {
        // 3 px × 2 rows of 4-byte pixels, pitch 16 (4 padding bytes a row).
        let mut rows = vec![0u8; 32];
        for (i, b) in rows.iter_mut().enumerate() {
            *b = i as u8;
        }
        let (out, row) = pack_rows(&rows, 16, 3, 2, Some(4));
        assert_eq!(row, 12);
        assert_eq!(out, [(0..12).collect::<Vec<u8>>(), (16..28).collect()].concat());
        // Unknown size: rows kept as copied.
        let (kept, row) = pack_rows(&rows, 16, 3, 2, None);
        assert_eq!((kept.len(), row), (32, 16));
        // A short buffer stops at what it holds.
        let (short, _) = pack_rows(&rows[..20], 16, 3, 2, Some(4));
        assert_eq!(short.len(), 16);
    }

    #[test]
    fn format_sizes() {
        assert_eq!(bytes_per_pixel(DXGI_FORMAT_R16G16B16A16_FLOAT), Some(8));
        assert_eq!(bytes_per_pixel(DXGI_FORMAT_R16G16_FLOAT), Some(4));
        assert_eq!(bytes_per_pixel(DXGI_FORMAT_R32_FLOAT), Some(4));
        assert_eq!(bytes_per_pixel(DXGI_FORMAT_R10G10B10A2_UNORM), Some(4));
        assert_eq!(bytes_per_pixel(DXGI_FORMAT_BC7_UNORM), None);
    }

    #[test]
    fn constants_little_endian() {
        assert_eq!(constant_bytes(&[1, 0x0403_0201]), [1, 0, 0, 0, 1, 2, 3, 4]);
        assert_eq!(constant_bytes(&[1.5f32.to_bits()]), 1.5f32.to_le_bytes());
    }

    #[test]
    fn about_lists_every_file() {
        let pics = [
            PictureRecord { input: Input::NHudless, width: 4, height: 2, format: DXGI_FORMAT_R16G16B16A16_FLOAT.0, row_bytes: 32, bytes: 64 },
            PictureRecord { input: Input::NextDepth, width: 2, height: 1, format: DXGI_FORMAT_R32_FLOAT.0, row_bytes: 8, bytes: 8 },
        ];
        let slides = [
            SlideRecord { k: 1, a: 0.5, mode: 0, constants: vec![0; 62] },
            SlideRecord { k: 2, a: f32::NAN, mode: 1, constants: vec![] },
        ];
        let j = about_json(FrameId(7), &pics, &slides);
        assert!(j.starts_with("{\n  \"frame\": 7,"));
        assert!(j.contains("\"input\": \"n-hudless\", \"file\": \"n-hudless.raw\", \"width\": 4, \"height\": 2, \"dxgi_format\": 10, \"row_bytes\": 32, \"bytes\": 64"));
        assert!(j.contains("\"file\": \"n1-depth.raw\""));
        assert!(j.contains("{\"k\": 1, \"a\": 0.5, \"mode\": 0, \"file\": \"slide-1.bin\", \"dwords\": 62}"));
        assert!(j.contains("\"a\": null"));
        // Balanced: a JSON object with two arrays, no trailing commas.
        assert_eq!(j.matches('{').count(), j.matches('}').count());
        assert!(!j.contains(",\n  ]"));
    }

    #[test]
    fn frames_taken_in_order() {
        assert_eq!(takes(None, FrameId(5), 0, 2), Take::NewFrame);
        assert_eq!(takes(Some(FrameId(5)), FrameId(5), 1, 2), Take::SameFrame);
        assert_eq!(takes(Some(FrameId(5)), FrameId(6), 1, 2), Take::NewFrame);
        assert_eq!(takes(Some(FrameId(6)), FrameId(6), 2, 2), Take::SameFrame);
        assert_eq!(takes(Some(FrameId(6)), FrameId(7), 2, 2), Take::Done);
        assert_eq!(takes(None, FrameId(1), 0, 0), Take::Done);
    }

    #[test]
    fn off_by_default() {
        // The skeleton's (and every non-AMD card's) config has CAPTURE 0: nothing is wanted or recorded.
        assert!(!wanted());
        poll();
        reset();
    }
}
