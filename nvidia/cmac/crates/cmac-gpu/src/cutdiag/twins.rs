//! L-K6 and PO-M1 of the cut plan (`CMAC_CUT_DIAG`): the depth textures' colour twins
//! (`crate::host`'s `twin_in`/`twin_out`). For each depth texture with a twin, by a small number
//! of its own (`#n`, first seen first): its size and host format, whether its twin is of a
//! stencil plane (copied through a buffer) and has a depth-plane twin; the copies out of the twin
//! (`twin_out`) and into it (`twin_in`) and the phases they were in; those `CMAC_TWIN_ASKED_GATE`
//! left out as idle; between an out and the next in, the depth texture's writable and read-only
//! DSV binds and its clears (`crate::draw`'s targets, `crate::list`'s `clear_dsv`); and for a
//! stencil twin, a checksum of the stencil bytes each copy moved (its buffer read back,
//! [`super::readback`]): an in that brings back the bytes of the out before is a copy that
//! changed nothing (L-K6's clean flag would skip it).
//!
//! Once a run: the card's `PSSpecifiedStencilRefSupported` (SV_StencilRef from a pixel shader,
//! what L-K6 (b) needs). Every report a line per depth texture seen (`cut diag twin`) and the
//! black box's `cut_twin` (963, `aux` the texture's number).
//!
//! What this cannot see: the copies of a depth plane's twin (no checksum: 4 bytes a texel, a
//! read-back of the whole texture each copy), SRV uses and copy sources of the depth texture.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A checksum to come: `None` until its read-back lands.
type Sum = Arc<Mutex<Option<u64>>>;

/// Most out/in pairs waiting for their checksums.
const MOST_PAIRS: usize = 512;

#[derive(Default)]
struct Depth {
    number: u32,
    width: u64,
    height: u32,
    format: u32,
    stencil: bool,
    plane: bool,
    outs: u64,
    ins: u64,
    idle: u64,
    /// The phases outs and ins were in (bits by phase number).
    out_phases: [u64; 4],
    in_phases: [u64; 4],
    /// Since the last out: writable binds, read-only binds, clears; and its checksum.
    since_out: Option<([u64; 3], Option<Sum>)>,
    /// Pairs (an out, the next in) this window, the binds and clears between summed.
    pairs: u64,
    between: [u64; 3],
    /// Pairs whose checksums are to be compared, and those compared: the same, different.
    waiting: Vec<(Sum, Sum)>,
    compared: u64,
    same: u64,
}

impl Depth {
    fn flags(&self) -> u64 {
        u64::from(self.stencil) | u64::from(self.plane) << 1
    }

    /// Pairs whose two checksums have landed, compared and let go.
    fn compare(&mut self) {
        let (mut compared, mut same) = (0, 0);
        self.waiting.retain(|(out, back)| {
            let (Some(a), Some(b)) = (*out.lock().unwrap_or_else(|e| e.into_inner()), *back.lock().unwrap_or_else(|e| e.into_inner()))
            else {
                return true;
            };
            compared += 1;
            same += u64::from(a == b);
            false
        });
        self.compared += compared;
        self.same += same;
        let len = self.waiting.len();
        if len > MOST_PAIRS {
            self.waiting.drain(..len - MOST_PAIRS);
        }
    }
}

fn phases_text(bits: &[u64; 4]) -> String {
    let p: Vec<String> = (0..256usize).filter(|&i| bits[i / 64] >> (i % 64) & 1 != 0).map(|i| i.to_string()).collect();
    if p.is_empty() { "none".to_owned() } else { p.join(",") }
}

fn set_phase(bits: &mut [u64; 4]) {
    let p = usize::from(super::phase().unwrap_or(255));
    bits[p / 64] |= 1 << (p % 64);
}

static DEPTHS: Mutex<Option<HashMap<usize, Depth>>> = Mutex::new(None);

/// A copy between depth texture `texture` (the host texture's own pointer) and its twin was
/// recorded (`colour`: into the twin, `twin_in`; else out of it), or left out as idle (`idle`);
/// `sum`, for a stencil twin's, the checksum to come of the bytes it moved.
fn noted(texture: usize, desc: (u64, u32, u32), kinds: (bool, bool), colour: bool, idle: bool, sum: Option<Sum>) {
    let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
    let depths = guard.get_or_insert_with(HashMap::new);
    let next = depths.len() as u32;
    let d = depths.entry(texture).or_insert_with(|| Depth {
        number: next,
        width: desc.0,
        height: desc.1,
        format: desc.2,
        stencil: kinds.0,
        plane: kinds.1,
        ..Depth::default()
    });
    d.plane |= kinds.1;
    if idle {
        d.idle += 1;
        return;
    }
    if colour {
        d.ins += 1;
        set_phase(&mut d.in_phases);
        if let Some((between, out_sum)) = d.since_out.take() {
            d.pairs += 1;
            for (a, b) in d.between.iter_mut().zip(between) {
                *a += b;
            }
            if let (Some(out), Some(back)) = (out_sum, sum) {
                d.waiting.push((out, back));
            }
        }
    } else {
        d.outs += 1;
        set_phase(&mut d.out_phases);
        d.since_out = Some(([0; 3], sum));
    }
}

/// `crate::host`'s `twin_copy` (`CMAC_CUT_DIAG` on): the copy of depth texture `depth` into its
/// twin (`colour`) or out of it was recorded on `list` (or left out, `idle`). For a stencil twin,
/// its buffer (which holds the stencil bytes the copy moved) is read back for a checksum where
/// `read_back`: not for a copy in left out or a copy out drawn by SV_StencilRef (L-K6, `crate::twinfast`),
/// which fill no buffer.
pub(crate) fn copied(
    list: &crate::host::HostList,
    depth: &crate::resource::HostTexture,
    twin: &crate::resource::Twin,
    colour: bool,
    idle: bool,
    read_back: bool,
) {
    use windows::core::Interface;
    // SAFETY: a plain query of a live texture.
    let d = unsafe { depth.texture.GetDesc() };
    let sum = match (&twin.through, idle) {
        (Some(through), false) if read_back => {
            // SAFETY: a plain query of a live buffer.
            let len = unsafe { through.GetDesc() }.Width;
            let slot: Sum = Arc::new(Mutex::new(None));
            let landed = slot.clone();
            // (The twin's buffer rests in the common state after the copies; their last
            // transition ordered them before this read.)
            super::readback::copy(list, through, 0, len, false, move |bytes| {
                *landed.lock().unwrap_or_else(|e| e.into_inner()) = Some(super::readback::checksum(bytes));
            })
            .then_some(slot)
        }
        _ => None,
    };
    noted(
        depth.texture.as_raw() as usize,
        (d.Width, d.Height, d.Format.0 as u32),
        (twin.through.is_some(), twin.has_plane()),
        colour,
        idle,
        sum,
    );
}

/// The host depth texture `texture` was bound as a DSV (`writable`: for depth or stencil writes), or
/// cleared (`clear`), on a list: counted for a texture with a twin since its last out.
pub(crate) fn depth_used(texture: usize, writable: bool, clear: bool) {
    if !super::on() {
        return;
    }
    let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(d) = guard.as_mut().and_then(|m| m.get_mut(&texture)) else { return };
    if let Some((between, _)) = d.since_out.as_mut() {
        between[if clear {
            2
        } else if writable {
            0
        } else {
            1
        }] += 1;
    }
}

fn line(d: &Depth, frames: u64) -> String {
    let f = frames.max(1) as f64;
    let pairs = d.pairs.max(1) as f64;
    format!(
        "cut diag twin (L-K6, PO-M1, CMAC_CUT_DIAG) depth #{} {}x{} format {} {} over {frames} frames, a frame: {:.2} out \
         (phases {}), {:.2} in (phases {}), {:.2} left out idle (CMAC_TWIN_ASKED_GATE); between an out and the next in \
         ({} pairs), a pair: writable DSV binds {:.2}, read-only DSV binds {:.2}, clears {:.2}; stencil checksums: {} \
         ins compared with the out before, {} of them the same bytes (a copy that changed nothing), {} waiting",
        d.number,
        d.width,
        d.height,
        d.format,
        match (d.stencil, d.plane) {
            (true, true) => "stencil twin and depth-plane twin",
            (true, false) => "stencil twin",
            _ => "colour twin",
        },
        d.outs as f64 / f,
        phases_text(&d.out_phases),
        d.ins as f64 / f,
        phases_text(&d.in_phases),
        d.idle as f64 / f,
        d.pairs,
        d.between[0] as f64 / pairs,
        d.between[1] as f64 / pairs,
        d.between[2] as f64 / pairs,
        d.compared,
        d.same,
        d.waiting.len(),
    )
}

/// The black box's `cut_twin` (963) for one depth texture: outs, ins, idle ones ×10 a frame and the
/// pairs (16 bits each); writable binds, read-only binds, clears between pairs, and the frames
/// (16 bits each); ins compared (high 32) and of them the same bytes (low 32); its width, height,
/// host format and flags (bit 0 a stencil twin, bit 1 a depth-plane twin; 16 bits each).
fn event(d: &Depth, frames: u64) -> [u64; 4] {
    use super::{pack16, pack32, x10};
    [
        pack16([x10(d.outs, frames), x10(d.ins, frames), x10(d.idle, frames), d.pairs]),
        pack16([d.between[0], d.between[1], d.between[2], frames]),
        pack32(d.compared, d.same),
        pack16([d.width, u64::from(d.height), u64::from(d.format), d.flags()]),
    ]
}

/// Once a run: whether the card takes SV_StencilRef from a pixel shader.
fn caps_once() {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS};
        let Some(host) = crate::host::host_if_initialized() else { return };
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        // SAFETY: a plain query into a structure of the size given.
        let asked = unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                (&raw mut options).cast(),
                size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
            )
        };
        let line = match &asked {
            Ok(()) => format!(
                "cut diag caps (L-K6, CMAC_CUT_DIAG): PSSpecifiedStencilRefSupported {}",
                options.PSSpecifiedStencilRefSupported.as_bool()
            ),
            Err(e) => format!("cut diag caps (L-K6, CMAC_CUT_DIAG): the card's options could not be read ({e})"),
        };
        super::logged(line);
        if mudskipper_blackbox::running() {
            crate::blackbox::note_cut_caps(u64::from(asked.is_ok() && options.PSSpecifiedStencilRefSupported.as_bool()));
        }
    });
}

pub(crate) fn report(frames: u64, bb: bool) {
    caps_once();
    let mut out: Vec<(String, u16, [u64; 4])> = Vec::new();
    {
        let mut guard = DEPTHS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(depths) = guard.as_mut() else { return };
        for d in depths.values_mut() {
            d.compare();
            if d.outs + d.ins + d.idle == 0 {
                continue;
            }
            out.push((line(d, frames), d.number.min(0xFFFF) as u16, event(d, frames)));
            // (The window's counts start again; what stands between an out and its in stays.)
            *d = Depth {
                number: d.number,
                width: d.width,
                height: d.height,
                format: d.format,
                stencil: d.stencil,
                plane: d.plane,
                since_out: d.since_out.take(),
                waiting: std::mem::take(&mut d.waiting),
                ..Depth::default()
            };
        }
    }
    out.sort_by_key(|o| o.1);
    for (line, number, event) in out {
        super::logged(line);
        if bb {
            crate::blackbox::note_cut_twin(number, event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(v: Option<u64>) -> Sum {
        Arc::new(Mutex::new(v))
    }

    #[test]
    fn pairs_sum_what_stands_between_and_compare_landed_checksums() {
        let mut d = Depth::default();
        d.since_out = Some(([1, 3, 0], Some(sum(Some(5)))));
        d.pairs = 1;
        d.between = [1, 3, 0];
        d.waiting.push((sum(Some(5)), sum(Some(5))));
        d.waiting.push((sum(Some(5)), sum(Some(6))));
        let later = sum(None);
        d.waiting.push((sum(Some(5)), later.clone()));
        d.compare();
        assert_eq!((d.compared, d.same, d.waiting.len()), (2, 1, 1));
        *later.lock().unwrap() = Some(5);
        d.compare();
        assert_eq!((d.compared, d.same, d.waiting.len()), (3, 2, 0));
        d.outs = 20;
        d.ins = 10;
        d.stencil = true;
        let l = line(&d, 10);
        assert!(l.contains("stencil twin over 10 frames, a frame: 2.00 out"), "{l}");
        assert!(l.contains("(1 pairs), a pair: writable DSV binds 1.00, read-only DSV binds 3.00"), "{l}");
        assert!(l.contains("3 ins compared with the out before, 2 of them the same bytes"), "{l}");
        let e = event(&d, 10);
        assert_eq!(e[2], (3 << 32) | 2);
        assert_eq!(e[3] & 0xFFFF, 1);
    }

    #[test]
    fn phases_print_as_numbers() {
        let mut bits = [0u64; 4];
        bits[0] |= 1 << 1;
        bits[1] |= 1 << 14; // 78
        bits[3] |= 1 << 63; // 255
        assert_eq!(phases_text(&bits), "1,78,255");
        assert_eq!(phases_text(&[0; 4]), "none");
    }

    #[test]
    fn waiting_pairs_are_bounded() {
        let mut d = Depth::default();
        for _ in 0..MOST_PAIRS + 10 {
            d.waiting.push((sum(None), sum(None)));
        }
        d.compare();
        assert_eq!(d.waiting.len(), MOST_PAIRS);
    }
}
