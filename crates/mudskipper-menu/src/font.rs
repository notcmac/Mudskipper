// Moved here from larp's `larp-gpu` `overlay\font.rs` on 2026-12-07 (plan
// UI-1), unchanged but for the `pub` marks, so both engines' overlays can use
// the same letters.
//! The overlay's font: our own glyphs for the printable ASCII characters,
//! five pixels wide and nine high (seven above the baseline, two below
//! it), drawn here by hand. `#` is a pixel set; rows top to bottom, split
//! by `/`. [`glyph`] smooths them to ten by eighteen (Scale2x), which
//! rounds the diagonals.
//!
//! 2026-12-11, the user's note (words left out): (words left out), with (words left out)
//!: the grid's text (larp's classic panels on both
//! of larp's builds: the classic F1 menu, its controls and review pages, and
//! the panels drawn where the painted look cannot start) no longer uses these
//! pixel letters. [`cell_mask`] draws every character in a system face
//! through GDI, smoothed at the output's own size. The grid lays its text out
//! in cells of one width (a character's advance is the cell's, `CELL_W` in
//! `larp-gpu` `overlay.rs`), so the face is a monospace one made for screens:
//! Cascadia Mono, or Consolas where it is missing ([`MONO_FACES`]); a
//! proportional face would leave gaps in narrow letters and crowd wide ones.
//! The menus that measure each word (the painter's `paint`, `side`, `panel`)
//! use the proportional faces of `paint.rs`. [`glyph`] stays, unchanged, for
//! where GDI cannot draw (off Windows, or a failed set-up).

/// Glyphs from 0x20 (space) to 0x7E (tilde).
const GLYPHS: [&str; 95] = [
    "...../...../...../...../...../...../...../...../.....", // space
    "..#../..#../..#../..#../..#../...../..#../...../.....", // !
    ".#.#./.#.#./...../...../...../...../...../...../.....", // "
    ".#.#./.#.#./#####/.#.#./#####/.#.#./.#.#./...../.....", // #
    "..#../.####/#.#../.###./..#.#/####./..#../...../.....", // $
    "##.../##..#/...#./..#../.#.../#..##/...##/...../.....", // %
    ".##../#..#./#.#../.#.../#.#.#/#..#./.##.#/...../.....", // &
    "..#../..#../...../...../...../...../...../...../.....", // '
    "...#./..#../.#.../.#.../.#.../..#../...#./...../.....", // (
    ".#.../..#../...#./...#./...#./..#../.#.../...../.....", // )
    "...../..#../#.#.#/.###./#.#.#/..#../...../...../.....", // *
    "...../..#../..#../#####/..#../..#../...../...../.....", // +
    "...../...../...../...../...../..#../..#../.#.../.....", // ,
    "...../...../...../#####/...../...../...../...../.....", // -
    "...../...../...../...../...../...../..#../...../.....", // .
    "...../....#/...#./..#../.#.../#..../...../...../.....", // /
    ".###./#...#/#..##/#.#.#/##..#/#...#/.###./...../.....", // 0
    "..#../.##../..#../..#../..#../..#../.###./...../.....", // 1
    ".###./#...#/....#/...#./..#../.#.../#####/...../.....", // 2
    "#####/...#./..#../...#./....#/#...#/.###./...../.....", // 3
    "...#./..##./.#.#./#..#./#####/...#./...#./...../.....", // 4
    "#####/#..../####./....#/....#/#...#/.###./...../.....", // 5
    "..##./.#.../#..../####./#...#/#...#/.###./...../.....", // 6
    "#####/....#/...#./..#../.#.../.#.../.#.../...../.....", // 7
    ".###./#...#/#...#/.###./#...#/#...#/.###./...../.....", // 8
    ".###./#...#/#...#/.####/....#/...#./.##../...../.....", // 9
    "...../...../..#../...../...../..#../...../...../.....", // :
    "...../...../..#../...../...../..#../.#.../...../.....", // ;
    "...#./..#../.#.../#..../.#.../..#../...#./...../.....", // <
    "...../...../#####/...../#####/...../...../...../.....", // =
    ".#.../..#../...#./....#/...#./..#../.#.../...../.....", // >
    ".###./#...#/....#/...#./..#../...../..#../...../.....", // ?
    ".###./#...#/....#/.##.#/#.#.#/#.#.#/.###./...../.....", // @
    ".###./#...#/#...#/#####/#...#/#...#/#...#/...../.....", // A
    "####./#...#/#...#/####./#...#/#...#/####./...../.....", // B
    ".###./#...#/#..../#..../#..../#...#/.###./...../.....", // C
    "###../#..#./#...#/#...#/#...#/#..#./###../...../.....", // D
    "#####/#..../#..../####./#..../#..../#####/...../.....", // E
    "#####/#..../#..../####./#..../#..../#..../...../.....", // F
    ".###./#...#/#..../#.###/#...#/#...#/.####/...../.....", // G
    "#...#/#...#/#...#/#####/#...#/#...#/#...#/...../.....", // H
    ".###./..#../..#../..#../..#../..#../.###./...../.....", // I
    "..###/...#./...#./...#./...#./#..#./.##../...../.....", // J
    "#...#/#..#./#.#../##.../#.#../#..#./#...#/...../.....", // K
    "#..../#..../#..../#..../#..../#..../#####/...../.....", // L
    "#...#/##.##/#.#.#/#.#.#/#...#/#...#/#...#/...../.....", // M
    "#...#/#...#/##..#/#.#.#/#..##/#...#/#...#/...../.....", // N
    ".###./#...#/#...#/#...#/#...#/#...#/.###./...../.....", // O
    "####./#...#/#...#/####./#..../#..../#..../...../.....", // P
    ".###./#...#/#...#/#...#/#.#.#/#..#./.##.#/...../.....", // Q
    "####./#...#/#...#/####./#.#../#..#./#...#/...../.....", // R
    ".####/#..../#..../.###./....#/....#/####./...../.....", // S
    "#####/..#../..#../..#../..#../..#../..#../...../.....", // T
    "#...#/#...#/#...#/#...#/#...#/#...#/.###./...../.....", // U
    "#...#/#...#/#...#/#...#/#...#/.#.#./..#../...../.....", // V
    "#...#/#...#/#...#/#.#.#/#.#.#/#.#.#/.#.#./...../.....", // W
    "#...#/#...#/.#.#./..#../.#.#./#...#/#...#/...../.....", // X
    "#...#/#...#/#...#/.#.#./..#../..#../..#../...../.....", // Y
    "#####/....#/...#./..#../.#.../#..../#####/...../.....", // Z
    ".###./.#.../.#.../.#.../.#.../.#.../.###./...../.....", // [
    "...../#..../.#.../..#../...#./....#/...../...../.....", // backslash
    ".###./...#./...#./...#./...#./...#./.###./...../.....", // ]
    "..#../.#.#./#...#/...../...../...../...../...../.....", // ^
    "...../...../...../...../...../...../#####/...../.....", // _
    ".#.../..#../...../...../...../...../...../...../.....", // `
    "...../...../.###./....#/.####/#...#/.####/...../.....", // a
    "#..../#..../#.##./##..#/#...#/#...#/####./...../.....", // b
    "...../...../.###./#..../#..../#...#/.###./...../.....", // c
    "....#/....#/.##.#/#..##/#...#/#...#/.####/...../.....", // d
    "...../...../.###./#...#/#####/#..../.###./...../.....", // e
    "..##./.#..#/.#.../###../.#.../.#.../.#.../...../.....", // f
    "...../...../.####/#...#/#...#/#...#/.####/....#/.###.", // g
    "#..../#..../#.##./##..#/#...#/#...#/#...#/...../.....", // h
    "..#../...../.##../..#../..#../..#../.###./...../.....", // i
    "...#./...../..##./...#./...#./...#./...#./#..#./.##..", // j
    "#..../#..../#..#./#.#../##.../#.#../#..#./...../.....", // k
    ".##../..#../..#../..#../..#../..#../.###./...../.....", // l
    "...../...../##.#./#.#.#/#.#.#/#.#.#/#.#.#/...../.....", // m
    "...../...../#.##./##..#/#...#/#...#/#...#/...../.....", // n
    "...../...../.###./#...#/#...#/#...#/.###./...../.....", // o
    "...../...../####./#...#/#...#/#...#/####./#..../#....", // p
    "...../...../.####/#...#/#...#/#...#/.####/....#/....#", // q
    "...../...../#.##./##..#/#..../#..../#..../...../.....", // r
    "...../...../.###./#..../.###./....#/####./...../.....", // s
    ".#.../.#.../###../.#.../.#.../.#..#/..##./...../.....", // t
    "...../...../#...#/#...#/#...#/#..##/.##.#/...../.....", // u
    "...../...../#...#/#...#/#...#/.#.#./..#../...../.....", // v
    "...../...../#...#/#...#/#.#.#/#.#.#/.#.#./...../.....", // w
    "...../...../#...#/.#.#./..#../.#.#./#...#/...../.....", // x
    "...../...../#...#/#...#/#...#/#...#/.####/....#/.###.", // y
    "...../...../#####/...#./..#../.#.../#####/...../.....", // z
    "...#./..#../..#../.#.../..#../..#../...#./...../.....", // {
    "..#../..#../..#../..#../..#../..#../..#../...../.....", // |
    ".#.../..#../..#../...#./..#../..#../.#.../...../.....", // }
    "...../...../.#.../#.#.#/...#./...../...../...../.....", // ~
];

/// A glyph's size before smoothing.
pub const WIDTH: usize = 5;
pub const HEIGHT: usize = 9;

/// The glyph of `c` as rows of bits (bit 4 the left column), a box for
/// what the font does not have.
fn rows(c: char) -> [u8; HEIGHT] {
    let code = c as u32;
    if !(0x20..0x7F).contains(&code) {
        return [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F, 0, 0];
    }
    let mut out = [0u8; HEIGHT];
    for (row, text) in GLYPHS[(code - 0x20) as usize]
        .split('/')
        .enumerate()
        .take(HEIGHT)
    {
        out[row] = text
            .bytes()
            .fold(0, |bits, b| (bits << 1) | u8::from(b == b'#'));
    }
    out
}

/// The glyph of `c` smoothed to twice its size: `2 * HEIGHT` rows of
/// `2 * WIDTH` pixels, true where set.
pub fn glyph(c: char) -> [[bool; 2 * WIDTH]; 2 * HEIGHT] {
    let rows = rows(c);
    let at = |x: isize, y: isize| {
        (0..WIDTH as isize).contains(&x)
            && (0..HEIGHT as isize).contains(&y)
            && rows[y as usize] >> (WIDTH as isize - 1 - x) & 1 != 0
    };
    let mut out = [[false; 2 * WIDTH]; 2 * HEIGHT];
    for y in 0..HEIGHT as isize {
        for x in 0..WIDTH as isize {
            // Scale2x: each pixel becomes four, a corner taking the colour
            // of the two neighbours beside it when those agree and the two
            // across disagree.
            let p = at(x, y);
            let (up, left, right, down) = (at(x, y - 1), at(x - 1, y), at(x + 1, y), at(x, y + 1));
            let e0 = if left == up && left != down && up != right {
                up
            } else {
                p
            };
            let e1 = if up == right && up != left && right != down {
                right
            } else {
                p
            };
            let e2 = if down == left && down != right && left != up {
                left
            } else {
                p
            };
            let e3 = if right == down && right != up && down != left {
                down
            } else {
                p
            };
            let (ox, oy) = (2 * x as usize, 2 * y as usize);
            out[oy][ox] = e0;
            out[oy][ox + 1] = e1;
            out[oy + 1][ox] = e2;
            out[oy + 1][ox + 1] = e3;
        }
    }
    out
}

/// The grid's monospace faces, the first one installed taken (2026-12-11, the
/// user's note (words left out): (words left out)): Cascadia Mono, Windows' own screen
/// face for code and terminals (Windows 11), then Consolas (every Windows
/// since Vista), then the older fixed faces.
pub const MONO_FACES: [&str; 4] = ["Cascadia Mono", "Consolas", "Lucida Console", "Courier New"];

/// Where a glyph's baseline is, in rows of [`HEIGHT`] scaled to the cell's
/// height: 14 of 18 down, as [`glyph`]'s, so a head row's large first span and
/// the small spans standing on its baseline still line up (2026-12-11).
pub const BASELINE_OF_18: u32 = 14;

/// `c`'s coverage in a grid cell `width_px` x `height_px` of the output
/// (0..=255, rows top to bottom, `width_px` a row): the cell is the
/// character's columns wide (one, or two for a wide character) and the glyph's
/// height high (18 before scaling, twice that in a head row's large span).
///
/// 2026-12-11, the user's note (words left out): (words left out) ("make it look 1 to 1
/// same for all menus"): a character one column wide is drawn in the first of
/// [`MONO_FACES`] installed, smoothed by GDI at this very size (crisp at every
/// scale, no pixel letters blown up), centred across the cell, its baseline
/// [`BASELINE_OF_18`] of 18 down; a wide one (CJK) as [`rasterize_unicode`]
/// draws it. Each character and size is drawn once and kept: a panel drawn
/// again costs a look-up per character. `None` off Windows or where GDI
/// fails: the caller draws [`glyph`] instead.
pub fn cell_mask(c: char, width_px: u32, height_px: u32, traditional_cjk: bool) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        if crate::i18n::char_width(c) == 2 {
            windows_gdi::rasterize(c, width_px, height_px, traditional_cjk)
        } else {
            windows_gdi::rasterize_cell(c, width_px, height_px)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (c, width_px, height_px, traditional_cjk);
        None
    }
}

/// Rasterises a non-ASCII Unicode character into a `width_px` x `height_px`
/// greyscale coverage mask (0..=255) using Windows GDI, cached per character
/// and size. Returns `None` on non-Windows targets or if GDI setup fails.
pub fn rasterize_unicode(
    c: char,
    width_px: u32,
    height_px: u32,
    traditional_cjk: bool,
) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        windows_gdi::rasterize(c, width_px, height_px, traditional_cjk)
    }
    #[cfg(not(windows))]
    {
        let _ = (c, width_px, height_px, traditional_cjk);
        None
    }
}

#[cfg(windows)]
mod windows_gdi {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};

    #[repr(C)]
    struct BitmapInfoHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bit_count: u16,
        compression: u32,
        size_image: u32,
        x_pels_per_meter: i32,
        y_pels_per_meter: i32,
        clr_used: u32,
        clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        header: BitmapInfoHeader,
        colors: [u32; 1],
    }

    #[repr(C)]
    struct GdiSize {
        cx: i32,
        cy: i32,
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn CreateDIBSection(
            hdc: *mut c_void,
            info: *const BitmapInfo,
            usage: u32,
            bits: *mut *mut c_void,
            section: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
        fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
        fn DeleteObject(object: *mut c_void) -> i32;
        #[allow(clippy::too_many_arguments)]
        fn CreateFontW(
            height: i32,
            width: i32,
            escapement: i32,
            orientation: i32,
            weight: i32,
            italic: u32,
            underline: u32,
            strikeout: u32,
            charset: u32,
            out_precision: u32,
            clip_precision: u32,
            quality: u32,
            pitch_and_family: u32,
            face: *const u16,
        ) -> *mut c_void;
        fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
        fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
        fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
        fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
        fn GetTextFaceW(hdc: *mut c_void, count: i32, face: *mut u16) -> i32;
        fn GdiFlush() -> i32;
        // For the grid's monospace cells (2026-12-11, the user's note (words left out)
        //: (words left out)): the text placed by its baseline and middle.
        fn SetTextAlign(hdc: *mut c_void, align: u32) -> u32;
    }

    const TRANSPARENT: i32 = 1;
    const ANTIALIASED_QUALITY: u32 = 4;
    const FW_NORMAL: i32 = 400;
    // (2026-12-11, the cells: a fixed-pitch face asked for, so that a missing
    // one is stood in for by another fixed one; text placed by its baseline,
    // centred on the point given.)
    const FIXED_PITCH: u32 = 1;
    const FF_MODERN: u32 = 0x30;
    const TA_CENTER: u32 = 6;
    const TA_BASELINE: u32 = 24;

    fn installed(families: &[&str]) -> Vec<u16> {
        let wide = |name: &str| name.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // SAFETY: self-owned DC and font objects, deleted before returning.
        let found = unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return wide(families[0]);
            }
            let found = families.iter().copied().find(|family| {
                let asked = wide(family);
                let font = CreateFontW(-16, 0, 0, 0, FW_NORMAL, 0, 0, 0, 1, 0, 0, 0, 0, asked.as_ptr());
                if font.is_null() {
                    return false;
                }
                let old = SelectObject(dc, font);
                if old.is_null() {
                    DeleteObject(font);
                    return false;
                }
                let mut got = [0u16; 64];
                let len = GetTextFaceW(dc, got.len() as i32, got.as_mut_ptr());
                SelectObject(dc, old);
                DeleteObject(font);
                let len = usize::try_from(len).unwrap_or(0).min(got.len());
                let got = String::from_utf16_lossy(&got[..len]);
                got.trim_end_matches('\0').eq_ignore_ascii_case(family)
            });
            DeleteDC(dc);
            found
        };
        wide(found.unwrap_or(families[0]))
    }

    fn face_for(c: char, traditional_cjk: bool) -> &'static [u16] {
        static LATIN: OnceLock<Vec<u16>> = OnceLock::new();
        static CJK_SC: OnceLock<Vec<u16>> = OnceLock::new();
        static CJK_TC: OnceLock<Vec<u16>> = OnceLock::new();
        if crate::i18n::char_width(c) == 2 {
            if traditional_cjk {
                CJK_TC.get_or_init(|| installed(&["Microsoft JhengHei UI", "Microsoft JhengHei", "Microsoft YaHei UI"]))
            } else {
                CJK_SC.get_or_init(|| installed(&["Microsoft YaHei UI", "Microsoft YaHei", "SimHei"]))
            }
        } else {
            LATIN.get_or_init(|| installed(&["Consolas", "Segoe UI", "Tahoma"]))
        }
    }

    /// The grid cells' face: the first of [`super::MONO_FACES`] installed
    /// (2026-12-11, the user's note (words left out): (words left out)).
    fn mono_face() -> &'static [u16] {
        static MONO: OnceLock<Vec<u16>> = OnceLock::new();
        MONO.get_or_init(|| installed(&super::MONO_FACES))
    }

    /// What a mask was drawn for: the character, the cell's size and how
    /// (2026-12-11: the cells' monospace drawing beside the wide characters',
    /// each cached under its own kind).
    type CacheKey = (char, u32, u32, Kind);

    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Kind {
        /// A wide character, simplified or traditional Chinese faces.
        Wide { traditional_cjk: bool },
        /// A one-column character in the grid's monospace face.
        Cell,
    }

    static CACHE: OnceLock<Mutex<HashMap<CacheKey, Vec<u8>>>> = OnceLock::new();

    /// The mask kept for `key`, or drawn by `draw` and kept.
    fn cached(key: CacheKey, draw: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Some(hit.clone());
        }
        let mask = draw()?;
        cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, mask.clone());
        Some(mask)
    }

    /// `c` in a grid cell, monospace (2026-12-11, the user's note (words left out):
    /// (words left out); see [`super::cell_mask`]).
    pub fn rasterize_cell(c: char, width_px: u32, height_px: u32) -> Option<Vec<u8>> {
        if width_px == 0 || height_px == 0 {
            return None;
        }
        cached((c, width_px, height_px, Kind::Cell), || {
            // The em: 15.5 of the glyph's 18 rows, so the descenders (a quarter
            // of the em) end inside the cell's foot with the baseline 14 down,
            // and no wider than the cell allows (a monospace advance is 0.55 to
            // 0.6 of the em; 0.62 keeps a stand-in face inside too).
            let em = (height_px as f32 * 15.5 / 18.0).min(width_px as f32 / 0.62).round().max(6.0) as i32;
            let baseline = (height_px as f32 * super::BASELINE_OF_18 as f32 / 18.0).round() as i32;
            let pitch = FIXED_PITCH | FF_MODERN;
            draw_mask(c, (width_px, height_px), mono_face(), em, pitch, |dc, units| {
                // SAFETY: the DC is `draw_mask`'s, alive for this call; the text is ours.
                unsafe {
                    SetTextAlign(dc, TA_CENTER | TA_BASELINE);
                    TextOutW(dc, width_px as i32 / 2, baseline, units.as_ptr(), units.len() as i32);
                }
            })
        })
    }

    pub fn rasterize(
        c: char,
        width_px: u32,
        height_px: u32,
        traditional_cjk: bool,
    ) -> Option<Vec<u8>> {
        if width_px == 0 || height_px == 0 {
            return None;
        }
        cached((c, width_px, height_px, Kind::Wide { traditional_cjk }), || {
            // Font height slightly below cell height so ascenders/descenders fit cleanly.
            let font_px = ((height_px as f32 * 0.88).round() as i32).max(8);
            draw_mask(c, (width_px, height_px), face_for(c, traditional_cjk), font_px, 0, |dc, units| {
                let mut extent = GdiSize { cx: 0, cy: 0 };
                // SAFETY: the DC is `draw_mask`'s, alive for this call; the text and size are ours.
                unsafe {
                    GetTextExtentPoint32W(dc, units.as_ptr(), units.len() as i32, &mut extent);
                    let x = ((width_px as i32 - extent.cx) / 2).max(0);
                    let y = ((height_px as i32 - extent.cy) / 2).max(0);
                    TextOutW(dc, x, y, units.as_ptr(), units.len() as i32);
                }
            })
        })
    }

    /// `c` drawn white by `place` (given the DC and `c` in UTF-16) in `face` at
    /// `em` pixels into a black `width_px` x `height_px` picture, as coverage.
    /// (The DIB and font set-up the wide characters had, shared with the
    /// cells' since 2026-12-11; `pitch` is CreateFontW's pitch and family.)
    fn draw_mask(
        c: char,
        (width_px, height_px): (u32, u32),
        face: &[u16],
        em: i32,
        pitch: u32,
        place: impl FnOnce(*mut c_void, &[u16]),
    ) -> Option<Vec<u8>> {
        let mut utf16 = [0u16; 2];
        let units = c.encode_utf16(&mut utf16);

        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width: width_px as i32,
                height: -(height_px as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };

        let mut alpha = Vec::new();
        // SAFETY: DC, DIB section, and font are owned by this call and released before return.
        let ok = unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits_ptr: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &info, 0, &mut bits_ptr, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits_ptr.is_null() {
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
                DeleteDC(dc);
                return None;
            }
            let old_bmp = SelectObject(dc, bmp);
            let font = CreateFontW(-em, 0, 0, 0, FW_NORMAL, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY, pitch, face.as_ptr());
            if font.is_null() {
                SelectObject(dc, old_bmp);
                DeleteObject(bmp);
                DeleteDC(dc);
                return None;
            }
            let old_font = SelectObject(dc, font);

            let total = (width_px * height_px) as usize;
            std::ptr::write_bytes(bits_ptr.cast::<u32>(), 0, total);
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, 0x00FF_FFFF);

            place(dc, units);
            GdiFlush();

            let raw = std::slice::from_raw_parts(bits_ptr.cast::<u32>(), total);
            alpha.reserve(total);
            for &pixel in raw {
                let r = (pixel >> 16) & 0xFF;
                let g = (pixel >> 8) & 0xFF;
                let b = pixel & 0xFF;
                let lum = ((r + 2 * g + b) / 4) as u8;
                alpha.push(lum);
            }

            SelectObject(dc, old_font);
            DeleteObject(font);
            SelectObject(dc, old_bmp);
            DeleteObject(bmp);
            DeleteDC(dc);
            true
        };

        ok.then_some(alpha)
    }
}

// 2026-12-11, the user's note (words left out): (words left out): the grid's letters now
// come from a system monospace face through GDI ([`cell_mask`]); these check
// that a letter comes out, inside its cell, on the baseline the head rows
// line up by, and that a second draw is the kept one.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// The rows and columns of `mask` (`w` wide) with any ink: (top, bottom, left, right).
    fn inked(mask: &[u8], w: usize) -> Option<(usize, usize, usize, usize)> {
        let mut out: Option<(usize, usize, usize, usize)> = None;
        for (i, &a) in mask.iter().enumerate() {
            if a > 64 {
                let (x, y) = (i % w, i / w);
                out = Some(match out {
                    None => (y, y, x, x),
                    Some((t, b, l, r)) => (t.min(y), b.max(y), l.min(x), r.max(x)),
                });
            }
        }
        out
    }

    #[test]
    fn a_cell_letter_is_drawn_inside_its_cell_at_every_menu_scale() {
        // The grid's cell (12 x 18 before scaling) at the scales the panels
        // use: 1080p, 1440p, 4K, and a head row's large span at 4K.
        for (w, h) in [(12u32, 18u32), (16, 24), (24, 36), (48, 72)] {
            for c in ['H', 'M', 'W', 'g', 'y', '0', '%', '@', 'ã', 'ß'] {
                let mask = cell_mask(c, w, h, false).expect("GDI draws the letter");
                assert_eq!(mask.len(), (w * h) as usize);
                let (top, bottom, left, right) = inked(&mask, w as usize).unwrap_or_else(|| panic!("{c:?} at {w}x{h} has ink"));
                // Nothing cut at the cell's sides or (for ASCII, which has no
                // accents over its letters) its top; a letter without a
                // descender leaves the cell's foot clear (the descenders' room).
                assert!(left > 0 && right < w as usize - 1, "{c:?} at {w}x{h} stays inside its columns: {left}..{right}");
                assert!(top > 0 || !c.is_ascii(), "{c:?} at {w}x{h} is not cut at the top");
                if "HMW0".contains(c) {
                    let base = (h as f32 * BASELINE_OF_18 as f32 / 18.0).round() as usize;
                    assert!(bottom < base + 1, "{c:?} at {w}x{h} ends at {bottom}, over the descenders' room");
                }
            }
            // Capitals stand on the baseline, 14 of 18 down; a 'g' goes below it.
            let base = (h as f32 * BASELINE_OF_18 as f32 / 18.0).round() as usize;
            let (_, bottom, ..) = inked(&cell_mask('H', w, h, false).unwrap(), w as usize).unwrap();
            assert!(bottom + 1 >= base && bottom < base + 1, "'H' at {w}x{h} ends at {bottom}, baseline {base}");
            let (_, below, ..) = inked(&cell_mask('g', w, h, false).unwrap(), w as usize).unwrap();
            assert!(below > base, "'g' at {w}x{h} reaches under the baseline");
        }
    }

    #[test]
    fn a_space_is_empty_and_a_letter_drawn_again_is_the_kept_one() {
        assert!(cell_mask(' ', 12, 18, false).unwrap().iter().all(|&a| a == 0));
        assert_eq!(cell_mask('Q', 13, 19, false), cell_mask('Q', 13, 19, false));
        assert!(cell_mask('Q', 0, 18, false).is_none());
    }

    #[test]
    fn a_wide_character_keeps_its_own_faces() {
        // A Chinese character takes two cells and the Chinese face, as before.
        let mask = cell_mask('中', 24, 18, false).expect("GDI draws it");
        assert_eq!(mask, rasterize_unicode('中', 24, 18, false).unwrap());
        assert!(mask.iter().any(|&a| a > 64));
    }
}
