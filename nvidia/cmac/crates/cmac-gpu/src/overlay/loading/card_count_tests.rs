//! The loading watch's count on the card against the processor's count (waste hunt item 2,
//! 2026-12-29): [`CardCopy::record`] as the look records it, on Windows' software device (WARP),
//! over every value of every channel of every format read. Never installs anything in the
//! process-wide pass the host uses.

use super::super::{Cover, Ends, LIT_AT_MOST, ROWS, counts, lit_texel, share};
use super::*;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

/// The formats the look reads.
const READ: [DXGI_FORMAT; 6] = [
    DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT,
];

struct Warp {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    allocator: ID3D12CommandAllocator,
    pass: Pass,
    signal: u64,
    /// Last, so that it is given back after the device is gone.
    _alone: std::sync::MutexGuard<'static, ()>,
}

impl Warp {
    fn new() -> windows::core::Result<Self> {
        let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: plain creation on the software adapter.
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
            let device = device.unwrap();
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let pass = Pass::new(&device)?;
            Ok(Self { device, queue, fence, allocator, pass, signal: 0, _alone })
        }
    }

    /// A picture `w` x `h` of `format` whose texel `i` (row by row) is `texel(i)`, as the back buffer
    /// is at a look (a copy's destination); and its bytes laid out as its read-back copy holds them.
    /// The look recorded on it with [`CardCopy::record`], run: the card's counts and the processor's.
    fn look(&mut self, format: DXGI_FORMAT, (w, h): (u32, u32), texel: impl Fn(usize) -> Vec<u8>) -> windows::core::Result<(Option<(u32, u32)>, Option<(usize, usize)>, Option<(usize, usize)>)> {
        // SAFETY: every resource lives through the blocking fence wait.
        unsafe {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let mut picture: Option<ID3D12Resource> = None;
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut picture,
            )?;
            let picture = picture.unwrap();
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0;
            self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let pitch = footprint.Footprint.RowPitch as usize;
            let bytes = kind(format).unwrap().1 as usize;
            // (What is between the rows is the padding's: 0xA5, read by neither.)
            let mut rows = vec![0xA5u8; total as usize];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    rows[y * pitch + x * bytes..][..bytes].copy_from_slice(&texel(y * w as usize + x));
                }
            }
            let upload = buffer(&self.device, D3D12_HEAP_TYPE_UPLOAD, total, false, D3D12_RESOURCE_STATE_GENERIC_READ).unwrap();
            let mut at = std::ptr::null_mut();
            upload.0.Map(0, None, Some(&mut at))?;
            std::ptr::copy_nonoverlapping(rows.as_ptr(), at.cast::<u8>(), rows.len());
            upload.0.Unmap(0, None);
            self.allocator.Reset()?;
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &self.allocator, None)?;
            list.CopyTextureRegion(
                &D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&picture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                },
                0,
                0,
                0,
                &D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&upload.0),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
                },
                None,
            );
            let mut card = CardCopy::new(&self.device, &picture).expect("the card's copy");
            assert!(card.fits((w, h), format));
            // Twice, as two looks of the watch take it: the second starts from the states the
            // first left (and its counts start from zero again).
            for _ in 0..2 {
                card.record(&self.pass, &list, &picture, None);
            }
            list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            self.signal += 1;
            self.queue.Signal(&self.fence, self.signal)?;
            self.fence.SetEventOnCompletion(self.signal, Default::default())?;
            assert_eq!(self.device.GetDeviceRemovedReason(), Ok(()));
            let cpu = counts(format, &rows, pitch, (w as usize, h as usize));
            Ok((card.counts(), card.checked(), cpu))
        }
    }
}

/// A small sequence of numbers, always the same.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 16
    }
}

/// Texels of `format` that try every value of each colour channel (the others 0, then the others
/// random), every value in all three, the alpha random throughout, and random texels.
fn texels(format: DXGI_FORMAT) -> Vec<Vec<u8>> {
    let mut r = Lcg(format.0 as u64 * 7919 + 1);
    let mut out = Vec::new();
    match kind(format).unwrap().0 {
        0 => {
            for v in 0..=255u8 {
                for c in 0..3 {
                    let mut t = [0, 0, 0, r.next() as u8];
                    t[c] = v;
                    out.push(t.to_vec());
                    let mut t = [r.next() as u8 % 12, r.next() as u8 % 12, r.next() as u8 % 12, r.next() as u8];
                    t[c] = v;
                    out.push(t.to_vec());
                }
                out.push(vec![v, v, v, r.next() as u8]);
                // The alpha is no colour: lit alone, the texel is black.
                out.push(vec![0, 0, 0, v]);
            }
            for _ in 0..30_000 {
                out.push((r.next() as u32).to_le_bytes().to_vec());
            }
        }
        1 => {
            for v in 0..1024u32 {
                for c in 0..3 {
                    out.push((v << (10 * c) | (r.next() as u32 & 3) << 30).to_le_bytes().to_vec());
                    let others = (r.next() as u32 % 42) | (r.next() as u32 % 42) << 10 | (r.next() as u32 % 42) << 20;
                    out.push((others & !(1023 << (10 * c)) | v << (10 * c) | (r.next() as u32 & 3) << 30).to_le_bytes().to_vec());
                }
                out.push((v | v << 10 | v << 20 | (r.next() as u32 & 3) << 30).to_le_bytes().to_vec());
            }
            for _ in 0..30_000 {
                out.push((r.next() as u32).to_le_bytes().to_vec());
            }
        }
        _ => {
            let halves = |h: [u16; 4]| h.into_iter().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
            for v in 0..=u16::MAX {
                for c in 0..3 {
                    let mut t = [0, 0, 0, r.next() as u16];
                    t[c] = v;
                    out.push(halves(t));
                }
                // The alpha alone in its every value: black.
                out.push(halves([0, 0, 0, v]));
            }
            // Others dark (under 0x211F, or from 0x8000 on), one channel at the edges.
            for _ in 0..20_000 {
                let dark = |r: &mut Lcg| if r.next() % 2 == 0 { r.next() as u16 % 0x211F } else { 0x8000 | r.next() as u16 };
                let mut t = [dark(&mut r), dark(&mut r), dark(&mut r), r.next() as u16];
                t[(r.next() % 3) as usize] = [0x211E, 0x211F, 0x7FFF, 0x8000, 0x0000, 0xFFFF][(r.next() % 6) as usize];
                out.push(halves(t));
            }
            for _ in 0..30_000 {
                out.push(r.next().to_le_bytes().to_vec());
                out.push((r.next() << 32 | r.next() & 0xFFFF_FFFF).to_le_bytes().to_vec());
            }
        }
    }
    out
}

/// The look's edges for every format: 10/11, 40/41, 0x211E/0x211F, 0x7FFF/0x8000.
#[test]
fn the_values_tried_hold_every_edge_of_every_test() {
    for format in READ {
        let (_, is_lit) = lit_texel(format).unwrap();
        let all = texels(format);
        let edges: &[(Vec<u8>, bool)] = &match kind(format).unwrap().0 {
            0 => [(vec![10, 0, 0, 255], false), (vec![0, 11, 0, 0], true), (vec![0, 0, 10, 255], false), (vec![0, 0, 11, 0], true)],
            1 => [(40u32.to_le_bytes().to_vec(), false), ((41u32 << 10).to_le_bytes().to_vec(), true), ((40u32 << 20).to_le_bytes().to_vec(), false), ((41u32 << 20).to_le_bytes().to_vec(), true)],
            _ => {
                let h = |c: usize, v: u16| {
                    let mut t = [0u16; 4];
                    t[c] = v;
                    t.into_iter().flat_map(u16::to_le_bytes).collect::<Vec<u8>>()
                };
                [(h(0, 0x211E), false), (h(1, 0x211F), true), (h(2, 0x7FFF), true), (h(2, 0x8000), false)]
            }
        };
        // The colour of a texel, its alpha left out.
        let colour = |t: &[u8]| match t.len() {
            8 => t[..6].to_vec(),
            _ if format == DXGI_FORMAT_R10G10B10A2_UNORM => (u32::from_le_bytes([t[0], t[1], t[2], t[3]]) & 0x3FFF_FFFF).to_le_bytes().to_vec(),
            _ => t[..3].to_vec(),
        };
        for (texel, lit) in edges {
            assert_eq!(is_lit(texel), *lit, "{format:?}: {texel:?}");
            assert!(all.iter().any(|t| colour(t) == colour(texel)), "{format:?}: {texel:?} is tried");
        }
    }
}

/// Every format, every value: a picture whose rows read are all lit (and those between them all
/// black) counts all lit on the card; one whose rows read are all black (those between them lit)
/// counts none; and a picture of all of it mixed counts as the processor counts it. Errors cannot
/// cancel out: a texel the card tells wrongly takes one from the first or adds one to the second.
#[test]
fn the_card_counts_every_value_of_every_format_as_the_processor_does() -> windows::core::Result<()> {
    let mut warp = Warp::new()?;
    let w = 1000usize;
    for format in READ {
        let (_, is_lit) = lit_texel(format).unwrap();
        let all = texels(format);
        let (lit, dark): (Vec<&Vec<u8>>, Vec<&Vec<u8>>) = all.iter().partition(|t| is_lit(t));
        assert!(!lit.is_empty() && !dark.is_empty(), "{format:?}");
        for (read, between, all_lit) in [(&lit, &dark, true), (&dark, &lit, false)] {
            // Rows read: 0, 3, 6 ...; as many as the texels to try fill.
            let read_rows = read.len().div_ceil(w);
            let h = ROWS * (read_rows - 1) + 1 + (read_rows % 2);
            let (card, checked, cpu) = warp.look(format, (w as u32, h as u32), |i| {
                let (y, x) = (i / w, i % w);
                if y % ROWS == 0 { read[(y / ROWS * w + x) % read.len()].clone() } else { between[i % between.len()].clone() }
            })?;
            let seen = h.div_ceil(ROWS) * w;
            assert_eq!(cpu, Some((if all_lit { seen } else { 0 }, seen)), "{format:?} {h}: the processor");
            assert_eq!(card, Some((cpu.unwrap().0 as u32, seen as u32)), "{format:?} {h} all lit {all_lit}: the card");
            assert_eq!(checked, cpu, "{format:?}");
        }
        // All of it mixed, at sizes whose last rows are read or not.
        for (w, h) in [(1000u32, all.len().div_ceil(1000) as u32), (1, 1), (1, 2), (257, 3), (300, 4), (64, 7), (511, 11)] {
            let (card, checked, cpu) = warp.look(format, (w, h), |i| all[(i * 7) % all.len()].clone())?;
            let cpu = cpu.expect("read");
            assert_eq!(card, Some((cpu.0 as u32, cpu.1 as u32)), "{format:?} {w}x{h}");
            assert_eq!(checked, Some(cpu), "{format:?} {w}x{h}");
            assert_eq!(cpu.1, h.div_ceil(ROWS as u32) as usize * w as usize);
        }
    }
    Ok(())
}

/// The same counts give the same share to the bit, so every cover and watch-end decision is the
/// same: pictures lit around the most a black one may be ([`LIT_AT_MOST`]), counted on the card
/// and by the processor, decide alike look by look.
#[test]
fn the_card_decides_every_look_as_the_processor_does() -> windows::core::Result<()> {
    let mut warp = Warp::new()?;
    let (w, h) = (1280u32, 720u32);
    let seen = (h as usize).div_ceil(ROWS) * w as usize;
    let edge = (LIT_AT_MOST * seen as f32) as usize;
    // Black, a wheel at the most, one texel over, half lit, lit, black again.
    let script = [0, edge.saturating_sub(1), edge, edge + 1, edge + 2, seen / 2, seen, 0, 0, edge, seen];
    let format = DXGI_FORMAT_B8G8R8A8_UNORM;
    let start = Instant::now();
    let (mut cover_card, mut cover_cpu) = (Cover::default(), Cover::default());
    let (mut ends_card, mut ends_cpu) = (Ends::default(), Ends::default());
    for (n, &lit) in script.iter().cycle().take(script.len() * 4).enumerate() {
        let (card, checked, cpu) = warp.look(format, (w, h), |i| {
            let (y, x) = (i / w as usize, i % w as usize);
            let at = y / ROWS * w as usize + x;
            if y % ROWS == 0 && at < lit { vec![0, 200, 0, 255] } else { vec![3, 3, 3, 255] }
        })?;
        let (cpu, checked) = (cpu.unwrap(), checked.expect("the card's counts add up"));
        assert_eq!(card.map(|(l, s)| (l as usize, s as usize)), Some(cpu));
        let (a, b) = (share(checked.0, checked.1).unwrap(), share(cpu.0, cpu.1).unwrap());
        assert_eq!(a.to_bits(), b.to_bits(), "look {n}: {lit} lit");
        let now = start + Duration::from_millis(200 * n as u64);
        cover_card.saw(a <= LIT_AT_MOST, now);
        cover_cpu.saw(b <= LIT_AT_MOST, now);
        assert_eq!(cover_card.step(now).to_bits(), cover_cpu.step(now).to_bits());
        let world = |s: f32| s > LIT_AT_MOST;
        assert_eq!(ends_card.saw(cover_card.black_since, world(a), now), ends_cpu.saw(cover_cpu.black_since, world(b), now));
    }
    Ok(())
}

/// The count's program reads the formats [`lit_texel`] reads, no other, and their texels' sizes.
#[test]
fn the_card_reads_the_formats_the_processor_reads() {
    for f in 0..=191 {
        let format = DXGI_FORMAT(f);
        assert_eq!(kind(format).map(|k| k.1 as usize), lit_texel(format).map(|l| l.0), "{format:?}");
    }
}

#[test]
fn the_switch_is_an_amd_default_off_on_any_other_card_and_check_is_a_mode() {
    // (2026-12-29, waste hunt defaults on for amd: its hardware check flight showed 96 checked,
    // 0 differed, so it is in the AMD defaults table, every AMD card.)
    assert!(crate::amd_speed::AMD_DEFAULT_ON.contains(&SWITCH));
    assert!(!crate::amd_speed::AMD_DEFAULT_ON_RDNA3.contains(&SWITCH));
    assert_eq!(switch().name(), SWITCH);
    crate::amd_speed::test_card(false, || assert!(!switch().on(), "another card, no trial typed: off"));
    if std::env::var_os(SWITCH).is_none() {
        crate::amd_speed::test_card(true, || assert!(switch().on(), "AMD: on by the defaults table"));
    }
    assert_eq!(mode_for(false, Some("check")), Mode::Read);
    assert_eq!(mode_for(false, None), Mode::Read);
    assert_eq!(mode_for(true, None), Mode::Card);
    assert_eq!(mode_for(true, Some("1")), Mode::Card);
    assert_eq!(mode_for(true, Some(" Check ")), Mode::Check);
    assert!(line(3, 99_000_000, 1, 0, "the world shows").contains("3 looks counted on the card, 99.0 MB not read back, 1 checked, 0 differed"));
    assert_eq!((EV_COUNT, EV_CHECK), (707, 708));
    assert!(crate::amd_speed::plan_code(EV_COUNT) && crate::amd_speed::plan_code(EV_CHECK));
}

/// The count's own check (2026-12-29 review): with `=1` the first looks of a run are checked, and
/// more until one was of a lit picture (at most [`SELF_CHECKS_AT_MOST`]); `=check` checks every
/// look; off (or gone off) reads the copy alone.
#[test]
fn the_first_looks_of_a_run_check_the_cards_count() {
    // Due: the first two whatever the picture, then until a lit one agreed, at most ten in all.
    assert_eq!(SELF_CHECKS, 2);
    assert!(SELF_CHECKS_AT_MOST > SELF_CHECKS);
    for checked in 0..SELF_CHECKS {
        assert!(self_check_due(checked, true) && self_check_due(checked, false), "{checked}");
    }
    assert!(!self_check_due(SELF_CHECKS, true), "two agreed, one of them lit: over");
    for checked in SELF_CHECKS..SELF_CHECKS_AT_MOST {
        assert!(self_check_due(checked, false), "{checked}: no lit picture yet");
    }
    assert!(!self_check_due(SELF_CHECKS_AT_MOST, false), "at most ten");
    // The look's mode: `=1` checks while due, then counts on the card alone.
    assert_eq!(look_mode(Mode::Card, false, 0, false), Mode::Check);
    assert_eq!(look_mode(Mode::Card, false, 1, true), Mode::Check);
    assert_eq!(look_mode(Mode::Card, false, 2, true), Mode::Card);
    assert_eq!(look_mode(Mode::Card, false, 2, false), Mode::Check);
    assert_eq!(look_mode(Mode::Card, false, SELF_CHECKS_AT_MOST, false), Mode::Card);
    // `=check` checks every look; off, and gone off, read as before.
    for checked in [0, 2, 50] {
        assert_eq!(look_mode(Mode::Check, false, checked, true), Mode::Check);
        assert_eq!(look_mode(Mode::Read, false, checked, false), Mode::Read);
        for asked in [Mode::Card, Mode::Check, Mode::Read] {
            assert_eq!(look_mode(asked, true, checked, false), Mode::Read, "{asked:?}: gone off");
        }
    }
    assert!(self_check_line(2, true).contains("its own check is over, 2 looks counted by the card as by the processor (a lit picture among them)"));
}

/// A checked look's verdict: any difference in either count turns the card's count off in its own
/// check (a lit count too low over a lit picture, too high over a dark one, a seen count wrong, no
/// counts), never with `=check` (a measurement); lit as the processor's share says.
#[test]
fn a_count_that_differs_in_its_own_check_turns_the_cards_count_off() {
    let seen = 1280 * 240;
    let lit_share = (seen as f32 * LIT_AT_MOST) as usize + 1;
    for own in [true, false] {
        let agreed = verdict(own, Some((lit_share as u32, seen as u32)), Some((lit_share, seen)));
        assert_eq!(agreed, Verdict { differ: false, lit: true, off: false }, "{own}");
        let dark = verdict(own, Some((0, seen as u32)), Some((0, seen)));
        assert_eq!(dark, Verdict { differ: false, lit: false, off: false }, "{own}");
        // At the edge: lit at most LIT_AT_MOST is a dark picture.
        let edge = (seen as f32 * LIT_AT_MOST) as usize;
        assert!(!verdict(own, Some((edge as u32, seen as u32)), Some((edge, seen))).lit);
        for (card, cpu) in [
            (Some((0, seen as u32)), Some((lit_share, seen))),        // too low over a lit picture
            (Some((lit_share as u32, seen as u32)), Some((0, seen))), // too high over a dark one
            (Some((lit_share as u32 - 1, seen as u32)), Some((lit_share, seen))),
            (Some((0, seen as u32 - 1)), Some((0, seen))),
            (None, Some((0, seen))),
            (Some((0, seen as u32)), None),
        ] {
            let found = verdict(own, card, cpu);
            assert!(found.differ, "{card:?} {cpu:?}");
            assert_eq!(found.off, own, "{card:?} {cpu:?}: off in its own check alone");
        }
    }
}
