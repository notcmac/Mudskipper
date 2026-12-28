//! The mods' pictures: fetched for the cards in sight alone, kept on disk,
//! read by Windows' own picture codecs (PNG, JPEG, WebP and what else it
//! knows), and made ready in the size they are drawn at, corners round.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};

use super::super::addons;
use super::Tell;
use super::read::web;

/// A picture as GDI+ draws it: `w` by `h` pixels, premultiplied.
pub(in crate::launcher) struct Picture {
    pub(in crate::launcher) w: i32,
    pub(in crate::launcher) h: i32,
    pub(in crate::launcher) pixels: Vec<u32>,
}

/// An address and the size it is wanted in: width, height, corners.
type Wanted = (String, [i32; 3]);

enum State {
    Coming,
    /// There is none to show.
    Without,
    Here(Arc<Picture>),
}

#[derive(Default)]
struct Shelf {
    all: HashMap<Wanted, (State, u64)>,
    queue: VecDeque<Wanted>,
    workers: usize,
    /// Counts the looks: which picture was wanted last.
    looks: u64,
    swept: bool,
}

static SHELF: Mutex<Option<Shelf>> = Mutex::new(None);

/// The most pictures kept in memory, fetched at once, and waited for.
const MOST: usize = 80;
const WORKERS: usize = 3;
const WAITING: usize = 60;
/// The most a picture may weigh, and the most it may be wide or high.
const LIMIT: u64 = 12 << 20;
const LARGEST: u32 = 12_000;

fn shelf() -> MutexGuard<'static, Option<Shelf>> {
    let mut held = SHELF.lock().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert_with(Shelf::default);
    held
}

/// The picture at `url`, `w` by `h` pixels with corners of `round`, where it is
/// there; else it is fetched, and `tell` is told.
pub(in crate::launcher) fn get(url: &str, [w, h, round]: [i32; 3], tell: &Tell) -> Option<Arc<Picture>> {
    if w < 8 || h < 8 || !web(url) {
        return None;
    }
    let mut held = shelf();
    let shelf = held.as_mut()?;
    shelf.looks += 1;
    let (looks, wanted) = (shelf.looks, (url.to_owned(), [w, h, round]));
    if let Some((state, used)) = shelf.all.get_mut(&wanted) {
        *used = looks;
        return if let State::Here(picture) = state { Some(picture.clone()) } else { None };
    }
    if cfg!(test) {
        return None;
    }
    shelf.all.insert(wanted.clone(), (State::Coming, looks));
    shelf.queue.push_back(wanted);
    // (Scrolled past long ago: asked for again when it is in sight again.)
    while shelf.queue.len() > WAITING {
        if let Some(old) = shelf.queue.pop_front() {
            shelf.all.remove(&old);
        }
    }
    if shelf.workers < WORKERS {
        shelf.workers += 1;
        let (tell, sweeps) = (tell.clone(), !std::mem::replace(&mut shelf.swept, true));
        std::thread::spawn(move || {
            if sweeps {
                sweep();
            }
            work(&tell);
        });
    }
    None
}

fn work(tell: &Tell) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    // SAFETY: COM for this thread, let go below where it was taken.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    loop {
        let next = {
            let mut held = shelf();
            let Some(shelf) = held.as_mut() else { break };
            // (The one asked for last is the one in sight.)
            let next = shelf.queue.pop_back();
            if next.is_none() {
                shelf.workers -= 1;
            }
            next
        };
        let Some(wanted) = next else { break };
        let state = match fetch(&wanted.0).and_then(|bytes| ready(&bytes, wanted.1)) {
            Ok(picture) => State::Here(Arc::new(picture)),
            Err(e) => {
                tracing::debug!(error = %format!("{e:#}"), "a mod's picture cannot be shown");
                State::Without
            }
        };
        if let Some(shelf) = shelf().as_mut() {
            let used = shelf.looks;
            shelf.all.insert(wanted, (state, used));
            while shelf.all.values().filter(|(state, _)| matches!(state, State::Here(_))).count() > MOST {
                let oldest = shelf.all.iter().filter(|(_, (state, _))| matches!(state, State::Here(_))).min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone());
                let Some(oldest) = oldest else { break };
                shelf.all.remove(&oldest);
            }
        }
        tell();
    }
    if com {
        // SAFETY: the one taken above; nothing of COM's is held any more.
        unsafe { CoUninitialize() };
    }
}

fn folder() -> Option<PathBuf> {
    super::home().map(|home| home.join("market").join("pictures"))
}

/// The bytes at `url`, from the disk where they were fetched before.
fn fetch(url: &str) -> Result<Vec<u8>> {
    let kept = folder().map(|dir| -> Result<PathBuf> { Ok(dir.join(addons::sha256_of(url.as_bytes())?)) }).transpose()?;
    if let Some(bytes) = kept.as_ref().and_then(|at| std::fs::read(at).ok()).filter(|b| !b.is_empty()) {
        return Ok(bytes);
    }
    let mut bytes = Vec::new();
    addons::web_get(url, LIMIT, &web, &mut |chunk, _| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    if let Some(at) = kept {
        keep(&at, &bytes);
    }
    Ok(bytes)
}

fn keep(at: &Path, bytes: &[u8]) {
    let new = at.with_extension("new");
    let _ = at.parent().map(std::fs::create_dir_all);
    if std::fs::write(&new, bytes).is_err() || std::fs::rename(&new, at).is_err() {
        let _ = std::fs::remove_file(&new);
    }
}

/// Pictures kept for longer than a month go.
fn sweep() {
    let Some(dir) = folder() else { return };
    let month = Duration::from_secs(30 * 24 * 3600);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > month));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// How `from` is scaled to cover `to`, and where the part that shows begins.
fn cover(from: [u32; 2], to: [u32; 2]) -> ([u32; 2], [i32; 2]) {
    let scale = (f64::from(to[0]) / f64::from(from[0])).max(f64::from(to[1]) / f64::from(from[1]));
    let size = [0, 1].map(|i| ((f64::from(from[i]) * scale).round() as u32).max(to[i]));
    (size, [0, 1].map(|i| ((size[i] - to[i]) / 2) as i32))
}

/// The picture in `bytes` as it is drawn.
fn ready(bytes: &[u8], [w, h, round]: [i32; 3]) -> Result<Picture> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand, WICRect,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    let (wide, high) = (w as u32, h as u32);
    let mut raw = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: COM runs on this thread; `bytes` outlives the stream made over
    // it, and `raw` holds the rows asked for.
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let frame = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let mut size = [0u32; 2];
        let [fw, fh] = &mut size;
        frame.GetSize(fw, fh)?;
        ensure!(size.iter().all(|side| (1..=LARGEST).contains(side)), "a picture of {} by {}", size[0], size[1]);
        let (to, at) = cover(size, [wide, high]);
        let plain = factory.CreateFormatConverter()?;
        plain.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let scaled = factory.CreateBitmapScaler()?;
        scaled.Initialize(&plain, to[0], to[1], WICBitmapInterpolationModeFant)?;
        let part = WICRect { X: at[0], Y: at[1], Width: w, Height: h };
        scaled.CopyPixels(&part, wide * 4, &mut raw).context("reading the picture")?;
    }
    let mut pixels: Vec<u32> = raw.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p)).collect();
    corners(&mut pixels, w, h, round);
    Ok(Picture { w, h, pixels })
}

/// Rounds the corners of a premultiplied picture, soft at the edge.
fn corners(pixels: &mut [u32], w: i32, h: i32, round: i32) {
    let r = round.min(w / 2).min(h / 2);
    for y in 0..h {
        // (Only the rows of the corners.)
        let dy = if y < r { r - y } else if y >= h - r { y - (h - r - 1) } else { continue };
        for x in (0..r).chain(w - r..w) {
            let dx = if x < r { r - x } else { x - (w - r - 1) };
            let away = ((dx as f32 - 0.5).powi(2) + (dy as f32 - 0.5).powi(2)).sqrt();
            let share = (r as f32 - away + 0.5).clamp(0.0, 1.0);
            if share < 1.0 {
                let p = &mut pixels[(y * w + x) as usize];
                *p = u32::from_le_bytes(p.to_le_bytes().map(|c| (f32::from(c) * share).round() as u8));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_covers_its_place() {
        assert_eq!(cover([200, 100], [100, 100]), ([200, 100], [50, 0]));
        assert_eq!(cover([100, 400], [200, 100]), ([200, 800], [0, 350]));
        assert_eq!(cover([10, 10], [20, 20]), ([20, 20], [0, 0]));
    }

    /// A real source and a real picture. Run it by hand:
    /// `cargo test -p mudskipper over_the_net -- --ignored`.
    #[test]
    #[ignore = "asks the network"]
    fn a_source_and_a_picture_over_the_net() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let ask = |url: &str| {
            let mut bytes = Vec::new();
            addons::web_get(url, 8 << 20, &web, &mut |chunk, _| {
                bytes.extend_from_slice(chunk);
                Ok(())
            })?;
            Ok(bytes)
        };
        let listing = super::super::read::open("https://github.com/libsdl-org/SDL", &ask).unwrap();
        eprintln!("{}: {} listed, the first {:?} {:?} {:?}", listing.name, listing.mods.len(), listing.mods[0].title, listing.mods[0].version, listing.mods[0].file);
        assert!(listing.mods.iter().any(|m| !m.version.is_empty()));
        // SAFETY: COM for this test's thread, which ends with it.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let picture = ready(&fetch("https://github.githubassets.com/favicons/favicon.png").unwrap(), [64, 36, 6]).unwrap();
        assert!(picture.pixels.iter().any(|p| *p != 0));
    }

    #[test]
    fn a_picture_is_read_and_its_corners_are_round() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        // A bitmap file of 2 by 2 red pixels.
        let mut bmp = vec![b'B', b'M', 70, 0, 0, 0, 0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 1, 0, 24, 0];
        bmp.extend([0u8; 24]);
        for _ in 0..2 {
            bmp.extend([0, 0, 255, 0, 0, 255, 0, 0]);
        }
        // SAFETY: COM for this test's thread, which ends with it.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let picture = ready(&bmp, [32, 16, 6]).unwrap();
        assert_eq!((picture.w, picture.h, picture.pixels.len()), (32, 16, 512));
        assert_eq!(picture.pixels[8 * 32 + 16], 0xffff0000);
        for corner in [0, 31, 15 * 32, 511] {
            assert_eq!(picture.pixels[corner], 0, "{corner}");
        }
        assert!(ready(b"no picture", [32, 16, 6]).is_err());
    }
}
