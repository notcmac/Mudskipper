//! Mudskipper's logo in the game (2026-12-26): the
//! launcher's own picture, read once where the loading picture ([`super::loading`]) is painted.

/// The launcher's logo: a square PNG of 8 bits a channel with opacity, not interlaced (as every
/// picture the launcher's own test takes is).
static PNG: &[u8] = include_bytes!("../../../../../../apps/mudskipper/assets/mudskipper.png");

/// A picture: how wide, how high, its pixels row by row (colours not multiplied by the opacity).
pub(super) struct Picture {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<[u8; 4]>,
}

/// The logo's drawn part, `width` pixels wide, in the colours of the launcher's theme
/// (2026-12-30); on the default one it is the picture itself.
pub(super) fn wide(width: u32) -> Option<Picture> {
    painted(width, mudskipper_menu::skins::worn_fish())
}

fn painted(width: u32, ramp: Option<[u32; 3]>) -> Option<Picture> {
    let whole = read(PNG)?;
    let (from, to) = bounds(&whole)?;
    let mut drawn = sized(&whole, from, to, width.max(1) as usize);
    if let Some(ramp) = ramp {
        wear(&mut drawn, from, to[0] - from[0], whole.w, ramp);
    }
    Some(drawn)
}

/// `drawn` painted in a theme's `ramp` by the launcher's own painting (`mudskipper_menu::fish`),
/// which takes the whole square with the clear part around: `drawn` was `across` wide in one of
/// `side`, its corner at `from`.
fn wear(drawn: &mut Picture, from: [usize; 2], across: usize, side: usize, ramp: [u32; 3]) {
    let scale = drawn.w as f32 / across as f32;
    let [left, top] = from.map(|v| (v as f32 * scale).round() as usize);
    let side = ((side as f32 * scale).round() as usize).max(left + drawn.w + 1).max(top + drawn.h + 1);
    let mut square = vec![0u8; side * side * 4];
    let place = |i: usize| ((top + i / drawn.w) * side + left + i % drawn.w) * 4;
    for (i, &[r, g, b, a]) in drawn.pixels.iter().enumerate() {
        let part = |v: u8| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
        square[place(i)..][..4].copy_from_slice(&[part(b), part(g), part(r), a]);
    }
    mudskipper_menu::fish::wear(&mut square, side, side, ramp);
    for (i, own) in drawn.pixels.iter_mut().enumerate().filter(|(_, own)| own[3] > 0) {
        let a = u32::from(own[3]);
        let whole = |v: u8| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8;
        let p = &square[place(i)..][..3];
        *own = [whole(p[2]), whole(p[1]), whole(p[0]), own[3]];
    }
}

/// A PNG as above; none for any other kind, or one that is cut short.
fn read(png: &[u8]) -> Option<Picture> {
    let mut at = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut w, mut h, mut packed) = (0usize, 0usize, Vec::new());
    loop {
        let len = u32::from_be_bytes(at.get(..4)?.try_into().ok()?) as usize;
        let (kind, body) = (at.get(4..8)?, at.get(8..8 + len)?);
        match kind {
            b"IHDR" => {
                (w, h) = (u32::from_be_bytes(body.get(..4)?.try_into().ok()?) as usize, u32::from_be_bytes(body.get(4..8)?.try_into().ok()?) as usize);
                // Eight bits, colour with opacity, the one packing and filter there is, no interlace.
                if body.get(8..13)? != [8, 6, 0, 0, 0] || !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
                    return None;
                }
            }
            b"IDAT" => packed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        at = at.get(12 + len..)?;
    }
    if w == 0 {
        return None;
    }
    let row = w * 4;
    let mut raw = vec![0u8; (row + 1) * h];
    let mut state = zlib_rs::Inflate::new(true, 15);
    state.decompress(&packed, &mut raw, zlib_rs::InflateFlush::Finish).ok()?;
    if state.total_out() as usize != raw.len() {
        return None;
    }
    let mut out = vec![0u8; row * h];
    for y in 0..h {
        let line = &raw[y * (row + 1)..][..row + 1];
        let (done, rest) = out.split_at_mut(y * row);
        let above = (y > 0).then(|| &done[(y - 1) * row..]);
        for x in 0..row {
            let left = if x >= 4 { rest[x - 4] } else { 0 };
            let up = above.map_or(0, |a| a[x]);
            let corner = if x >= 4 { above.map_or(0, |a| a[x - 4]) } else { 0 };
            let guess = match line[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => {
                    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
                    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                    if pa <= pb && pa <= pc { left } else if pb <= pc { up } else { corner }
                }
                _ => return None,
            };
            rest[x] = line[x + 1].wrapping_add(guess);
        }
    }
    Some(Picture { w, h, pixels: out.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect() })
}

/// The corners of the part of `p` that is drawn (the second one is past it).
fn bounds(p: &Picture) -> Option<([usize; 2], [usize; 2])> {
    let (mut from, mut to) = ([usize::MAX; 2], [0usize; 2]);
    for (i, _) in p.pixels.iter().enumerate().filter(|(_, c)| c[3] > 8) {
        let at = [i % p.w, i / p.w];
        for axis in 0..2 {
            from[axis] = from[axis].min(at[axis]);
            to[axis] = to[axis].max(at[axis] + 1);
        }
    }
    (from[0] < to[0]).then_some((from, to))
}

/// The part of `p` between two corners, `width` wide: every pixel is the mean of what it covers.
fn sized(p: &Picture, from: [usize; 2], to: [usize; 2], width: usize) -> Picture {
    let (across, down) = (to[0] - from[0], to[1] - from[1]);
    let step = across as f32 / width as f32;
    let height = ((down as f32 / step).round() as usize).max(1);
    // What of each source pixel lies under pixel `i`, from `start` on, `n` of them.
    let under = |i: usize, start: usize, n: usize| {
        let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
        let last = (b.ceil() as usize).min(n);
        (a as usize..last.max(a as usize + 1).min(n)).map(move |s| (start + s, (b.min(s as f32 + 1.0) - a.max(s as f32)).max(1e-3)))
    };
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let (mut sum, mut solid, mut all) = ([0.0f32; 3], 0.0f32, 0.0f32);
            for (sy, wy) in under(y, from[1], down) {
                for (sx, wx) in under(x, from[0], across) {
                    let c = p.pixels[sy * p.w + sx];
                    let (part, alpha) = (wx * wy, wx * wy * f32::from(c[3]) / 255.0);
                    for i in 0..3 {
                        sum[i] += f32::from(c[i]) * alpha;
                    }
                    solid += alpha;
                    all += part;
                }
            }
            let c = sum.map(|v| if solid > 0.0 { (v / solid).round() as u8 } else { 0 });
            pixels.push([c[0], c[1], c[2], if all > 0.0 { (solid / all * 255.0).round() as u8 } else { 0 }]);
        }
    }
    Picture { w: width, h: height, pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_is_read_and_cut_to_what_is_drawn() {
        let whole = read(PNG).expect("the launcher's own picture");
        assert_eq!((whole.w, whole.h), (1024, 1024));
        let (from, to) = bounds(&whole).expect("something is drawn");
        assert!(to[0] - from[0] > 900 && (300..700).contains(&(to[1] - from[1])), "{from:?} {to:?}");
        for width in [180u32, 360, 720] {
            let p = wide(width).expect("a logo");
            assert_eq!((p.w, p.pixels.len()), (width as usize, p.w * p.h));
            let solid = p.pixels.iter().filter(|c| c[3] > 200).count();
            assert!(solid * 3 > p.pixels.len(), "{solid} of {}", p.pixels.len());
            // Its own colours: orange and violet, no grey picture.
            let much = |f: fn(&[u8; 4]) -> bool| p.pixels.iter().filter(|c| c[3] > 200 && f(c)).count() * 40 > solid;
            assert!(much(|c| c[0] > c[2].saturating_add(40)) && much(|c| c[2] > c[1].saturating_add(30)));
        }
    }

    /// On the default theme it is the picture itself, byte for byte; on every other its shape, its
    /// outline and its pupils stay and most of the rest is painted anew.
    #[test]
    fn the_logo_wears_the_launchers_theme() {
        use mudskipper_menu::skins;
        let whole = read(PNG).expect("the launcher's own picture");
        let (from, to) = bounds(&whole).expect("something is drawn");
        let own = sized(&whole, from, to, 573);
        assert!(painted(573, skins::fish(0, None)).expect("a logo").pixels == own.pixels, "the default stays");
        for (n, skin) in skins::ALL.iter().enumerate().skip(1) {
            let mut new = Picture { w: own.w, h: own.h, pixels: own.pixels.clone() };
            let began = std::time::Instant::now();
            wear(&mut new, from, to[0] - from[0], whole.w, skins::fish(n, None).expect("colours"));
            eprintln!("{}: painted in {:.1} ms", skin.id, began.elapsed().as_secs_f32() * 1000.0);
            let (mut solid, mut changed) = (0, 0);
            for (was, is) in own.pixels.iter().zip(&new.pixels) {
                assert_eq!(was[3], is[3], "{}: the shape", skin.id);
                if was[3] == 255 && was[..3].iter().all(|&v| v <= 60) {
                    assert_eq!(was, is, "{}: the outline and the pupils", skin.id);
                } else if was[3] == 255 {
                    solid += 1;
                    changed += usize::from(was[..3].iter().zip(&is[..3]).any(|(a, b)| a.abs_diff(*b) > 24));
                }
            }
            assert!(changed * 10 >= solid * 8, "{}: {changed} of {solid} painted", skin.id);
        }
    }

    #[test]
    fn a_picture_of_another_kind_or_cut_short_is_none() {
        assert!(read(b"GIF89a").is_none());
        assert!(read(&PNG[..PNG.len() / 2]).is_none());
        let mut other = PNG.to_vec();
        other[25] = 2; // (colour without opacity)
        assert!(read(&other).is_none());
    }

    /// The mean of what lies under a pixel: nothing drawn beside a colour does not darken it.
    #[test]
    fn it_is_made_smaller_without_a_dark_edge() {
        let p = Picture { w: 4, h: 2, pixels: vec![[200, 100, 0, 255], [0; 4], [200, 100, 0, 255], [200, 100, 0, 255], [200, 100, 0, 255], [0; 4], [200, 100, 0, 255], [200, 100, 0, 255]] };
        let s = sized(&p, [0, 0], [4, 2], 2);
        assert_eq!((s.w, s.h), (2, 1));
        assert_eq!(s.pixels[1], [200, 100, 0, 255]);
        assert_eq!(s.pixels[0][..3], [200, 100, 0]);
        assert!((126..=129).contains(&s.pixels[0][3]), "{:?}", s.pixels[0]);
    }
}
