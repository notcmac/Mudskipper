//! What GDFG's passes asked of the rest of Mudskipper's AMD engine, answered in cmac.

/// Whether a cost switch's variable turns it on: set, and not `0` (the AMD engine's `switch::on`).
pub(crate) fn switch_on(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v != "0")
}

/// Whether the frame had the title's UI and no HUD-less picture (the AMD engine's `framegen::hudless_missed`):
/// never in cmac, whose frames either carry the interface as planes of the present, laid over every shown
/// frame (`crate::planes`), or come with [`crate::hudless`]'s picture; a frame without either is generated with
/// its interface moved, as cmac's other generators do.
pub(crate) fn hudless_missed() -> bool {
    false
}

/// The AMD engine's HUD-first slots (`hudfirst`): not in cmac, so the last frame is always our own copy
/// (`MUD_FG_LAST_HUDLESS` has nothing to read).
pub(crate) fn hudfirst_on() -> bool {
    false
}

/// A shot's folder (the AMD engine's `overlay::record::shot_folder`): `%LOCALAPPDATA%\mudskipper\shots\gdfg-<ms>`
/// (else the temporary folder's).
pub(crate) fn shot_folder() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    Some(base.join("mudskipper").join("shots").join(format!("gdfg-{ms}")))
}

/// A shot was taken into `folder`.
pub(crate) fn shot(folder: &std::path::Path) {
    tracing::info!(folder = %folder.display(), "GDFG frame generation: a shot of every view taken");
}

/// A PNG of `width * height` pixels of 8-bit RGB, for the shots (the AMD engine's `png::png`).
pub(crate) fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = width as usize * 3;
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for line in rgb.chunks_exact(row.max(1)) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut png, b"IHDR", &header);
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (idat, _) = zlib_rs::compress_slice(&mut compressed, &raw, zlib_rs::DeflateConfig::new(3));
    chunk(&mut png, b"IDAT", idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = zlib_rs::crc32::crc32(0, &png[start..]);
    png.extend(crc.to_be_bytes());
}
