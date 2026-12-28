//! Where the texels of a read back go: a copy of a texture, or of a box of it, into one of the
//! title's buffers (2026-12-28).
//!
//! The card copies them into a buffer of ours, packed as closely as D3D12 lets rows lie, and once
//! the list has run they go from there into the title's memory. Only what the copy writes lands:
//! our buffers are used again and again, and what an earlier copy left in one must not end up
//! beside a picture that fills only a part of the title's buffer.

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE3D};

use super::{PlacedFootprint, element};

/// The rows a read back lands in title memory, counted from the first byte it writes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Landing {
    /// The bytes of a row, and from one row to the next in title memory.
    pub(crate) row: usize,
    pub(crate) pitch: usize,
    /// The rows of a slice.
    pub(crate) lines: usize,
    /// The slices, and the bytes from one to the next in title memory.
    pub(crate) slices: usize,
    pub(crate) slice: usize,
}

/// One slice of `rows` rows of `row` bytes, `pitch` apart.
impl From<[usize; 3]> for Landing {
    fn from([row, rows, pitch]: [usize; 3]) -> Self {
        Landing { row, pitch, lines: rows, slices: 1, slice: 0 }
    }
}

impl Landing {
    /// The bytes from one row to the next in our buffer.
    pub(crate) fn host_pitch(self) -> usize {
        self.row.max(1).next_multiple_of(256)
    }

    /// The bytes of our buffer.
    fn host_bytes(self) -> u64 {
        (self.host_pitch() * self.lines * self.slices) as u64
    }

    /// The bytes of title memory from the first it writes to the last.
    pub(crate) fn span(self) -> usize {
        if self.row == 0 || self.lines == 0 || self.slices == 0 {
            return 0;
        }
        let rows = (self.lines - 1).saturating_mul(self.pitch).saturating_add(self.row);
        (self.slices - 1).saturating_mul(self.slice).saturating_add(rows)
    }

    /// Where each row lies in our buffer, and where in title memory.
    pub(crate) fn rows(self) -> impl Iterator<Item = (usize, usize)> {
        let host = self.host_pitch();
        (0..self.slices).flat_map(move |slice| {
            (0..self.lines).map(move |line| ((slice * self.lines + line) * host, slice * self.slice + line * self.pitch))
        })
    }
}

/// The texels a copy of `subresource` of a texture takes: the box's, or without one the whole mip
/// level's. None: an empty box, which copies nothing.
pub(crate) fn texels(source: &D3D12_RESOURCE_DESC, subresource: u32, region: Option<[u32; 6]>) -> Option<[u32; 3]> {
    if let Some([left, top, front, right, bottom, back]) = region {
        return (left < right && top < bottom && front < back).then(|| [right - left, bottom - top, back - front]);
    }
    let mip = subresource % u32::from(source.MipLevels).max(1);
    let deep = if source.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { source.DepthOrArraySize } else { 1 };
    let level = |size: u32| (size >> mip.min(31)).max(1);
    Some([level(u32::try_from(source.Width).unwrap_or(u32::MAX)), level(source.Height), level(u32::from(deep))])
}

/// A read back into a title footprint, worked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReadBack {
    /// The footprint in our buffer, which holds what is copied and nothing beside it, and the
    /// bytes that buffer needs.
    pub(crate) host: PlacedFootprint,
    pub(crate) host_bytes: u64,
    /// The first byte written, from the title footprint's own.
    pub(crate) first: u64,
    pub(crate) landing: Landing,
}

impl PlacedFootprint {
    /// `texels` texels of a texture of format `source`, copied to texel `corner` of this footprint
    /// (`whole`: a mip level with no box, whose size is cut to the footprint's; that of a picture's
    /// second plane is not told apart from the first's).
    pub(crate) fn read_back(&self, corner: [u32; 3], texels: [u32; 3], whole: bool, source: u32) -> Option<ReadBack> {
        let (bytes, block) = element(self.format)?;
        // A block of a compressed texture may go to one texel of a plain format as large, and back.
        let source_block = element(source).map_or(block, |(_, block)| block);
        let [x, y, z] = corner.map(u64::from);
        if !x.is_multiple_of(block) || !y.is_multiple_of(block) {
            return None;
        }
        let (x, y) = (x / block, y / block);
        // What the footprint has from that corner on, in blocks, rows of blocks and slices.
        let across = u64::from(self.width).div_ceil(block).checked_sub(x)?;
        let down = u64::from(self.height).div_ceil(block);
        let (below, behind) = (down.checked_sub(y)?, u64::from(self.depth.max(1)).checked_sub(z)?);
        let [mut w, mut h, mut d] = texels.map(u64::from);
        (w, h) = (w.div_ceil(source_block), h.div_ceil(source_block));
        if whole {
            (w, h, d) = (w.min(across), h.min(below), d.min(behind));
        }
        if w == 0 || h == 0 || d == 0 || w > across || h > below || d > behind {
            return None;
        }
        let pitch = u64::from(self.row_pitch);
        let slice = pitch.checked_mul(down)?;
        let landing = Landing {
            row: usize::try_from(w * bytes).ok()?,
            pitch: self.row_pitch as usize,
            lines: usize::try_from(h).ok()?,
            slices: usize::try_from(d).ok()?,
            slice: usize::try_from(slice).ok()?,
        };
        let host = PlacedFootprint {
            offset: 0,
            format: self.format,
            width: u32::try_from(w * block).ok()?,
            height: u32::try_from(h * block).ok()?,
            depth: u32::try_from(d).ok()?,
            row_pitch: u32::try_from(landing.host_pitch()).ok()?,
        };
        Some(ReadBack { host, host_bytes: landing.host_bytes(), first: z.checked_mul(slice)? + y * pitch + x * bytes, landing })
    }

    /// Whether its rows lie as D3D12 lets them lie in a buffer of the host's.
    pub(crate) fn pitched_for_host(&self) -> bool {
        let row = element(self.format).map_or(u64::MAX, |(bytes, block)| u64::from(self.width).div_ceil(block) * bytes);
        self.row_pitch.is_multiple_of(256) && u64::from(self.row_pitch) >= row
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    const RGBA8: u32 = 28;
    const RGBA32F: u32 = 2;
    const RGBA32U: u32 = 3;
    const BC1: u32 = 71;
    const BC7: u32 = 98;

    fn footprint(format: u32, [width, height, depth]: [u32; 3], row_pitch: u32) -> PlacedFootprint {
        PlacedFootprint { offset: 512, format, width, height, depth, row_pitch }
    }

    fn texture(format: u32, [width, height, deep]: [u32; 3], mips: u16, volume: bool) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: if volume { D3D12_RESOURCE_DIMENSION_TEXTURE3D } else { D3D12_RESOURCE_DIMENSION_TEXTURE2D },
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: deep as u16,
            MipLevels: mips,
            Format: DXGI_FORMAT(format as i32),
            ..Default::default()
        }
    }

    #[test]
    fn a_whole_picture_lands_as_before() {
        // The two the title reads every frame, and a picture with rows the host pitches wider.
        for (format, size, pitch) in [(RGBA32F, [5, 1, 1], 256), (RGBA32F, [1, 1, 1], 256), (RGBA8, [864, 486, 1], 3456)] {
            let to = footprint(format, size, pitch);
            let back = to.read_back([0; 3], size, true, format).unwrap();
            let row = size[0] as usize * element(format).unwrap().0 as usize;
            assert_eq!(back.first, 0);
            assert_eq!(back.landing, Landing::from([row, size[1] as usize, pitch as usize]).with_slice(size[1] as usize * pitch as usize));
            assert_eq!(back.landing.span() as u64, to.bytes().unwrap());
            assert_eq!(back.host.row_pitch as usize, row.next_multiple_of(256));
            assert_eq!(back.host_bytes, u64::from(back.host.row_pitch) * u64::from(size[1]));
        }
    }

    impl Landing {
        fn with_slice(self, slice: usize) -> Self {
            Landing { slice, ..self }
        }
    }

    #[test]
    fn a_part_leaves_what_lies_beside_it() {
        // Three slices of four rows of twenty texels, 96 bytes from row to row.
        let to = footprint(RGBA8, [20, 4, 3], 96);
        let back = to.read_back([18, 1, 1], [2, 2, 2], false, RGBA8).unwrap();
        assert_eq!(back.first, 4 * 96 + 96 + 18 * 4);
        let mut title = vec![0xEE_u8; to.bytes().unwrap() as usize];
        let ours = vec![0x11_u8; back.host_bytes as usize];
        let mut written = Vec::new();
        for (from, at) in back.landing.rows() {
            let at = back.first as usize + at;
            title[at..at + back.landing.row].copy_from_slice(&ours[from..from + back.landing.row]);
            written.push((from, at));
        }
        // Rows 1 and 2 of slices 1 and 2; ours lie one behind the other.
        assert_eq!(written, [(0, 552), (256, 648), (512, 936), (768, 1032)]);
        assert_eq!(title.iter().filter(|&&b| b == 0x11).count(), 4 * 8);
        assert_eq!(back.landing.span(), 1032 + 8 - 552);
    }

    #[test]
    fn a_copy_past_the_footprint_is_refused() {
        let to = footprint(RGBA8, [20, 4, 3], 96);
        for (corner, size) in [
            ([19, 0, 0], [2, 1, 1]),
            ([0, 3, 0], [1, 2, 1]),
            ([0, 0, 2], [1, 1, 2]),
            ([21, 0, 0], [1, 1, 1]),
            ([u32::MAX, 0, 0], [2, 1, 1]),
            ([0, 0, 0], [0, 1, 1]),
        ] {
            assert_eq!(to.read_back(corner, size, false, RGBA8), None, "{corner:?} {size:?}");
        }
        // A level with no box is cut instead (the second plane of a film's picture).
        let cut = to.read_back([0; 3], [40, 8, 1], true, RGBA8).unwrap();
        assert_eq!((cut.host.width, cut.host.height, cut.host.depth), (20, 4, 1));
    }

    #[test]
    fn blocks_are_counted_as_blocks() {
        let to = footprint(BC1, [16, 12, 1], 48);
        let back = to.read_back([4, 4, 0], [8, 8, 1], false, BC1).unwrap();
        assert_eq!((back.first, back.landing.row, back.landing.lines), (48 + 8, 16, 2));
        assert_eq!(to.read_back([2, 4, 0], [8, 8, 1], false, BC1), None);
        // The smallest levels are less than a block and take a whole one.
        let small = footprint(BC7, [4, 4, 1], 256).read_back([0; 3], [2, 1, 1], true, BC7).unwrap();
        assert_eq!((small.host.width, small.host.height, small.landing.row), (4, 4, 16));
        // A block into one texel of a plain format as large.
        let plain = footprint(RGBA32U, [4, 2, 1], 256).read_back([0; 3], [16, 8, 1], false, BC7).unwrap();
        assert_eq!((plain.host.width, plain.host.height, plain.landing.row, plain.landing.lines), (4, 2, 64, 2));
    }

    #[test]
    fn a_level_without_a_box_has_its_own_size() {
        let flat = texture(RGBA8, [100, 60, 6], 3, false);
        assert_eq!(texels(&flat, 0, None), Some([100, 60, 1]));
        // Level 2 of the second picture of the row.
        assert_eq!(texels(&flat, 5, None), Some([25, 15, 1]));
        let volume = texture(RGBA8, [32, 16, 8], 6, true);
        assert_eq!(texels(&volume, 1, None), Some([16, 8, 4]));
        assert_eq!(texels(&volume, 5, None), Some([1, 1, 1]));
        assert_eq!(texels(&flat, 0, Some([9, 3, 1, 11, 5, 3])), Some([2, 2, 2]));
        for empty in [[9, 3, 0, 9, 5, 1], [9, 5, 0, 11, 3, 1], [0, 0, 1, 4, 4, 1]] {
            assert_eq!(texels(&flat, 0, Some(empty)), None);
        }
    }

    #[test]
    fn rows_the_host_can_hold_are_told_apart() {
        assert!(footprint(RGBA8, [64, 4, 1], 256).pitched_for_host());
        assert!(footprint(RGBA8, [64, 4, 1], 512).pitched_for_host());
        assert!(!footprint(RGBA8, [65, 4, 1], 256).pitched_for_host());
        assert!(!footprint(RGBA8, [60, 4, 1], 240).pitched_for_host());
    }
}
