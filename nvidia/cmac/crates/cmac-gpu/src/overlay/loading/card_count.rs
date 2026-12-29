//! AMD cards (2026-12-29, waste hunt item 2): the loading watch's look counts the lit texels on the
//! card and reads back 8 bytes, instead of copying the whole picture into read-back memory.
//!
//! Before it, each look (every [`super::LOOKS_EVERY`] while the watch runs) copied the 3840x2160
//! back buffer, about 33 MB, over the bus into read-back memory, and the processor read every
//! [`super::ROWS`]th row of it. The present's copy was 0.24-0.29 ms a frame in the watch's windows
//! against 0.08-0.115 ms outside them, its longest stretch 2.41-2.50 ms, and 26 of the 27 slowest
//! 1% frames of a Benchmark flight fell in its first 6 s [measured, waste hunt list item 2].
//!
//! With `CMAC_AMD_LOADING_CARD_COUNT=1` (typed on another card a trial; on an AMD card on by default since 2026-12-29, in the
//! AMD defaults table after its hardware check flight showed 96 checked, 0 differed; `=0` off) the picture is copied into a buffer in the card's own memory (the same footprint), a
//! dispatch tests the texels of the same rows with the same integer tests as [`super::lit_texel`]
//! ([`COUNT`]), and only the two counts, lit and seen, come back: 8 bytes. The share is then
//! [`super::share`] of the same two numbers, so every cover and watch-end decision is the one the
//! processor's count makes, at the time the read on the present makes it (`READ_ASIDE` made it
//! one look later). Proof: the tests run [`CardCopy::record`] on Windows' software device over
//! every value of every channel of every format read, against the processor's count.
//!
//! `CMAC_AMD_LOADING_CARD_COUNT=check` (a measurement): each look takes both, decides by the
//! processor's count, and compares the two (black box event `amd.loading_count_check`).
//! A count whose seen texels are not the picture's (a dispatch that did not run) turns the card's
//! count off for the run: from the next look on the copy is read as before.
//!
//! Its own check, on every card that runs it (2026-12-29 review: the WARP proof does not see a
//! card's driver, and a lit count that is wrong cannot be caught by the seen count alone): with
//! `=1` the first [`SELF_CHECKS`] looks of a run, and further looks until one of them was of a lit
//! picture (at most [`SELF_CHECKS_AT_MOST`]), are taken as `=check` takes them: the copy is read
//! by the processor beside the card's count, and the processor's count decides. A count of the
//! card that differs turns it off for the run ("the card's count differs from the processor's").
//! So a driver's fault in the program's atomics or bit tests is caught on a dark and on a lit
//! picture before the card's count decides anything [read in code].
//!
//! Black box: meta `speed.CMAC_AMD_LOADING_CARD_COUNT` (the switch), meta
//! `amd.loading_count_on_card` and event 707 (`amd.loading_count_on_card`) at the watch's end or
//! when the card's count goes off, event 708 per checked look; one log line at the first look.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::transition;

/// The switch's name.
pub(crate) const SWITCH: &str = "CMAC_AMD_LOADING_CARD_COUNT";

static CARD_COUNT: crate::amd_speed::Switch = crate::amd_speed::Switch::new(SWITCH);

/// Black box code `amd.loading_count_on_card` (the translator-pipeline range's spare 707): `aux`
/// 0 at the watch's end, 1 where the card's count went off; looks counted on the card, bytes not
/// read back, checked looks, mismatches.
pub(crate) const EV_COUNT: u16 = 707;
/// Black box code `amd.loading_count_check` (spare 708), one per checked look: `aux` bit 0 where
/// the two counts differ, bit 1 a look of the count's own check at a run's start (`=1`, not
/// `=check`); lit on the card, lit by the processor, `pack(seen on the card, seen by the
/// processor)`, the format.
pub(crate) const EV_CHECK: u16 = 708;

/// With `=1`, the looks at a run's start taken as `=check` takes them (the count's own check).
pub(crate) const SELF_CHECKS: u32 = 2;
/// Further looks are checked until one was of a lit picture, at most so many in all.
pub(crate) const SELF_CHECKS_AT_MOST: u32 = 10;

/// The card's count went off for this run (a count that did not add up, or no pass).
static OFF: AtomicBool = AtomicBool::new(false);
/// Looks counted on the card, of them checked, the checks that differed, bytes not read back.
static LOOKS: AtomicU32 = AtomicU32::new(0);
static CHECKS: AtomicU32 = AtomicU32::new(0);
static MISMATCHES: AtomicU32 = AtomicU32::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);
/// The count's own check: looks checked that agreed, and whether one of them was of a lit picture.
static SELF_CHECKED: AtomicU32 = AtomicU32::new(0);
static SELF_LIT: AtomicBool = AtomicBool::new(false);

/// How the look is taken on this run's card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The copy is read by the processor, as before (`=0`, or another card than AMD's with no trial typed).
    Read,
    /// Counted on the card, 8 bytes read back.
    Card,
    /// Both, decided by the processor's count, compared (`=check`).
    Check,
}

/// The mode for the switch's answer `on` on this card and its value. Pure.
pub(crate) fn mode_for(on: bool, value: Option<&str>) -> Mode {
    match (on, value.map(|v| v.trim().to_ascii_lowercase())) {
        (false, _) => Mode::Read,
        (true, Some(v)) if v == "check" => Mode::Check,
        (true, _) => Mode::Card,
    }
}

/// The mode the switch asks for this run (the card's count gone off not counted).
fn asked_mode() -> Mode {
    static VALUE: OnceLock<Option<String>> = OnceLock::new();
    mode_for(CARD_COUNT.on(), VALUE.get_or_init(|| std::env::var(SWITCH).ok()).as_deref())
}

/// Whether the next look of `Card` is still one of the count's own check: `checked` looks agreed
/// so far, `lit` one of them was of a lit picture. Pure.
pub(crate) fn self_check_due(checked: u32, lit: bool) -> bool {
    checked < SELF_CHECKS || (!lit && checked < SELF_CHECKS_AT_MOST)
}

/// The mode of a look for the mode asked, the card's count gone off (`off`) and the count's own
/// check so far (`checked`, `lit`). Pure.
pub(crate) fn look_mode(asked: Mode, off: bool, checked: u32, lit: bool) -> Mode {
    match asked {
        _ if off => Mode::Read,
        Mode::Card if self_check_due(checked, lit) => Mode::Check,
        asked => asked,
    }
}

/// This run's mode for the next look: the card's count gone off and its own check counted.
pub(crate) fn mode() -> Mode {
    look_mode(asked_mode(), OFF.load(Relaxed), SELF_CHECKED.load(Relaxed), SELF_LIT.load(Relaxed))
}

/// The kind of test the count's program makes for `format`, as [`super::lit_texel`]: 0 the
/// strongest of three 8-bit channels over 10, 1 of three 10-bit ones over 40, 2 any of three half
/// floats from 0x211F up to under 0x8000; none for a format that is not read. Its texel's bytes.
pub(crate) fn kind(format: DXGI_FORMAT) -> Option<(u32, u32)> {
    Some(match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => (0, 4),
        DXGI_FORMAT_R10G10B10A2_UNORM => (1, 4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => (2, 8),
        _ => return None,
    })
}

/// The count's program: one group a row read (row `group * every`), 256 threads across it; each
/// group adds its lit and seen texels to the two counts. The tests are [`super::lit_texel`]'s,
/// on the same little-endian words.
pub(crate) const COUNT: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer Look : register(b0) { uint pitch; uint width; uint kind; uint every; };
ByteAddressBuffer texels : register(t0);
RWByteAddressBuffer counts : register(u0);
groupshared uint lit_here;
groupshared uint seen_here;
bool lit8(uint v) { return max(max(v & 0xFFu, (v >> 8) & 0xFFu), (v >> 16) & 0xFFu) > 10u; }
bool lit10(uint v) { return max(max(v & 1023u, (v >> 10) & 1023u), (v >> 20) & 1023u) > 40u; }
bool lit_half(uint h) { return h >= 0x211Fu && h < 0x8000u; }
[RootSignature(RS)]
[numthreads(256, 1, 1)]
void main(uint3 group : SV_GroupID, uint at : SV_GroupIndex) {
    if (at == 0u) { lit_here = 0u; seen_here = 0u; }
    GroupMemoryBarrierWithGroupSync();
    uint row = group.x * every * pitch;
    uint lit = 0u;
    uint seen = 0u;
    for (uint x = at; x < width; x += 256u) {
        bool is_lit;
        if (kind == 2u) {
            uint2 v = texels.Load2(row + x * 8u);
            is_lit = lit_half(v.x & 0xFFFFu) || lit_half(v.x >> 16) || lit_half(v.y & 0xFFFFu);
        } else {
            uint v = texels.Load(row + x * 4u);
            is_lit = kind == 0u ? lit8(v) : lit10(v);
        }
        lit += is_lit ? 1u : 0u;
        seen += 1u;
    }
    InterlockedAdd(lit_here, lit);
    InterlockedAdd(seen_here, seen);
    GroupMemoryBarrierWithGroupSync();
    if (at == 0u) {
        counts.InterlockedAdd(0, lit_here);
        counts.InterlockedAdd(4, seen_here);
    }
}
"#;

/// The count's program and its root signature.
pub(crate) struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects, free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

impl Pass {
    pub(crate) fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let code = crate::host::compile(COUNT, windows::core::s!("main"), windows::core::s!("cs_5_1"))?;
        // SAFETY: the code lives through the calls; the root signature is inside it.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
            let pso: ID3D12PipelineState = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?;
            crate::host::name(&pso, || "cmac: the loading watch's count on the card".into());
            Ok(Self { root, pso })
        }
    }
}

/// The pass on the host's device, made at the first look that asks; none if it could not be made
/// (then the card's count goes off for the run).
pub(crate) fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        Pass::new(device)
            .map_err(|e| tracing::warn!(error = %e, "loading picture: the count on the card could not be made; the copy is read as before"))
            .ok()
    })
    .as_ref()
}

/// A buffer of the card's count.
#[derive(Clone)]
pub(crate) struct Buffer(pub(crate) ID3D12Resource);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Buffer {}
// SAFETY: as above.
unsafe impl Sync for Buffer {}

/// The look's copy in the card's memory, its counts and their way back.
pub(crate) struct CardCopy {
    /// The picture as the read-back copy holds it (the same footprint), in the card's memory.
    texels: Buffer,
    /// The two counts (lit, seen) the pass adds to; zeros to clear them; their read-back.
    counts: Buffer,
    zeros: Buffer,
    back: Buffer,
    pub(crate) footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// Held by the list until it has run.
    pub(crate) token: Arc<()>,
}

fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64, uav: bool, state: D3D12_RESOURCE_STATES) -> Option<Buffer> {
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..crate::poolheap::buffer_desc(bytes)
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).ok()? };
    let made = made?;
    if crate::host::host_if_initialized().is_some() {
        crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, &made);
    }
    Some(Buffer(made))
}

/// The counts' bytes (lit and seen, a word each; the buffer is a little larger).
const COUNTS: u64 = 8;

impl CardCopy {
    /// The buffers for a copy of `texture` (subresource 0); none where one cannot be made or the
    /// format is not read.
    pub(crate) fn new(device: &ID3D12Device, texture: &ID3D12Resource) -> Option<Self> {
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0;
        // SAFETY: a live texture; outputs for one subresource.
        unsafe {
            let desc = texture.GetDesc();
            device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
        }
        kind(footprint.Footprint.Format)?;
        let texels = buffer(device, D3D12_HEAP_TYPE_DEFAULT, total, false, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let counts = buffer(device, D3D12_HEAP_TYPE_DEFAULT, 256, true, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let zeros = buffer(device, D3D12_HEAP_TYPE_UPLOAD, 256, false, D3D12_RESOURCE_STATE_GENERIC_READ)?;
        let back = buffer(device, D3D12_HEAP_TYPE_READBACK, 256, false, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let mut at = std::ptr::null_mut();
        // SAFETY: an upload buffer of 256 bytes, written before it is unmapped.
        unsafe {
            zeros.0.Map(0, None, Some(&mut at)).ok()?;
            std::ptr::write_bytes(at.cast::<u8>(), 0, 256);
            zeros.0.Unmap(0, None);
        }
        Some(Self { texels, counts, zeros, back, footprint, token: Arc::new(()) })
    }

    /// Whether the copy was made for a picture of `size` in `format`.
    pub(crate) fn fits(&self, size: (u32, u32), format: DXGI_FORMAT) -> bool {
        let f = self.footprint.Footprint;
        (f.Width, f.Height, f.Format) == (size.0, size.1, format)
    }

    /// The rows the pass reads, and the texels it sees in them.
    fn rows(&self) -> (u32, u64) {
        let f = self.footprint.Footprint;
        let rows = f.Height.div_ceil(super::ROWS as u32);
        (rows, u64::from(rows) * u64::from(f.Width))
    }

    /// Records the look into `list`: `back` (a copy's destination, and one again after) copied into
    /// the card's buffer, counted, the counts copied back. `rows`: the cardzones rows of the copy
    /// and of the count (with the AMD counters), marked inside the present's copy layer.
    ///
    /// # Safety
    /// `list` is open; `back` is in `COPY_DEST` and of this copy's size and format; the buffers are
    /// in `COPY_DEST` (as made, and as each record leaves them).
    pub(crate) unsafe fn record(&mut self, pass: &Pass, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, rows: Option<(&'static str, &'static str)>) {
        let f = self.footprint.Footprint;
        let (kind, bytes) = kind(f.Format).expect("a format that is read (CardCopy::new)");
        let (groups, _) = self.rows();
        let (dest, source, read, write) = (
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        debug_assert!(f.RowPitch >= f.Width * bytes);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&self.texels.0) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: self.footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let words = [f.RowPitch, f.Width, kind, super::ROWS as u32];
        // SAFETY: the caller's; every resource is live and in the state each barrier says.
        unsafe {
            list.ResourceBarrier(&[transition(back, dest, source)]);
            if let Some((copy, _)) = rows {
                crate::cardzones::layer_mark(list, copy);
            }
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.CopyBufferRegion(&self.counts.0, 0, &self.zeros.0, 0, COUNTS);
            list.ResourceBarrier(&[transition(back, source, dest), transition(&self.texels.0, dest, read), transition(&self.counts.0, dest, write)]);
            if let Some((_, count)) = rows {
                crate::cardzones::layer_mark(list, count);
            }
            list.SetComputeRootSignature(&pass.root);
            list.SetPipelineState(&pass.pso);
            list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetComputeRootShaderResourceView(1, self.texels.0.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(2, self.counts.0.GetGPUVirtualAddress());
            list.Dispatch(groups, 1, 1);
            list.ResourceBarrier(&[transition(&self.counts.0, write, source)]);
            list.CopyBufferRegion(&self.back.0, 0, &self.counts.0, 0, COUNTS);
            list.ResourceBarrier(&[transition(&self.counts.0, source, dest), transition(&self.texels.0, read, dest)]);
        }
        self.token = Arc::new(());
    }

    /// The two counts, lit and seen, once the list has run; none where the read-back cannot be
    /// mapped.
    pub(crate) fn counts(&self) -> Option<(u32, u32)> {
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer no list writes any more (`token`), of 256 bytes; read before
        // it is unmapped.
        unsafe {
            self.back.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: COUNTS as usize }), Some(&mut data)).ok()?;
            let [lit, seen] = data.cast::<[u32; 2]>().read_unaligned();
            self.back.0.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Some((lit, seen))
        }
    }

    /// The counts as the processor's count gives them (lit, seen), when the card's seen texels are
    /// the picture's: else none (the dispatch did not run as asked).
    pub(crate) fn checked(&self) -> Option<(usize, usize)> {
        let (lit, seen) = self.counts()?;
        (u64::from(seen) == self.rows().1 && lit <= seen).then_some((lit as usize, seen as usize))
    }

    /// What the list holds until it has run.
    pub(crate) fn kept(&self) -> super::Kept {
        Arc::new((Arc::clone(&self.token), self.texels.clone(), self.counts.clone(), self.zeros.clone(), self.back.clone()))
    }

    /// The bytes a read-back copy would have taken over the bus.
    pub(crate) fn copy_bytes(&self) -> u64 {
        let f = self.footprint.Footprint;
        u64::from(f.RowPitch) * u64::from(f.Height.saturating_sub(1)) + u64::from(f.Width) * u64::from(kind(f.Format).map_or(0, |k| k.1))
    }
}

/// A look counted on the card: counted, and the first one said. `alone`: no read-back copy beside
/// it (not a checked look), so its copy's bytes were not read back.
pub(crate) fn counted(copy: &CardCopy, alone: bool) {
    if alone {
        SAVED.fetch_add(copy.copy_bytes().saturating_sub(COUNTS), Relaxed);
    }
    if LOOKS.fetch_add(1, Relaxed) == 0 {
        let f = copy.footprint.Footprint;
        tracing::info!(
            width = f.Width,
            height = f.Height,
            format = f.Format.0,
            "loading picture: the look counts its copy on the card and reads back 8 bytes, checked against the processor's count at a run's start (=check: every look) ({SWITCH}=0: the copy is read back as before)"
        );
        crate::amd_speed::meta("amd.loading_count_on_card", "on: the look counts on the card");
    }
}

/// What a checked look found: the two counts differ; the processor saw a lit picture; and, for a
/// look of the count's own check (`own`), whether the card's count goes off for the run (it
/// differs). Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub(crate) differ: bool,
    pub(crate) lit: bool,
    pub(crate) off: bool,
}

/// The verdict of a checked look: the card's counts `card` against the processor's `cpu`. Pure.
pub(crate) fn verdict(own: bool, card: Option<(u32, u32)>, cpu: Option<(usize, usize)>) -> Verdict {
    let differ = card.map(|(l, s)| (l as usize, s as usize)) != cpu;
    let lit = cpu.and_then(|(bright, seen)| super::share(bright, seen)).is_some_and(|share| share > super::LIT_AT_MOST);
    Verdict { differ, lit, off: own && differ }
}

/// A checked look (`=check`, or the count's own check at a run's start with `=1`): the card's
/// counts against the processor's (who decides the look). False where the card's count went off
/// for the run here (its own check, and the counts differ): the caller lets go of its copy.
pub(crate) fn compared(card: Option<(u32, u32)>, cpu: Option<(usize, usize)>, format: DXGI_FORMAT) -> bool {
    CHECKS.fetch_add(1, Relaxed);
    let own = asked_mode() == Mode::Card;
    let found = verdict(own, card, cpu);
    if found.differ {
        MISMATCHES.fetch_add(1, Relaxed);
        let how = if own { "=1, its own check" } else { "=check" };
        tracing::warn!(?card, ?cpu, format = format.0, "loading picture: the count on the card differs from the processor's ({SWITCH}{how})");
    }
    let (c, p) = (card.unwrap_or_default(), cpu.unwrap_or_default());
    let aux = u16::from(found.differ) | u16::from(own) << 1;
    crate::amd_speed::event(EV_CHECK, aux, [u64::from(c.0), p.0 as u64, mudskipper_blackbox::payload::pack_u32x2(u64::from(c.1), p.1 as u64), format.0 as u64]);
    if !own {
        return true;
    }
    if found.off {
        off("the card's count differs from the processor's");
        return false;
    }
    if found.lit {
        SELF_LIT.store(true, Relaxed);
    }
    let checked = SELF_CHECKED.fetch_add(1, Relaxed) + 1;
    let lit = SELF_LIT.load(Relaxed);
    if !self_check_due(checked, lit) {
        let text = self_check_line(checked, lit);
        tracing::info!("{text}");
        crate::amd_speed::meta("amd.loading_count_self_check", &text);
    }
    true
}

/// The count's own check's line once it is over. Pure.
pub(crate) fn self_check_line(checked: u32, lit: bool) -> String {
    let pictures = if lit { "a lit picture among them" } else { "no lit picture among them" };
    format!("loading picture ({SWITCH}): its own check is over, {checked} looks counted by the card as by the processor ({pictures}); the card's count decides from the next look")
}

/// The card's count goes off for the run (`why`); the copy is read as before from the next look.
pub(crate) fn off(why: &str) {
    if !OFF.swap(true, Relaxed) {
        tracing::warn!(why, "loading picture: the count on the card is off for this run; the copy is read back as before");
        say(1, why);
    }
}

/// The watch's end (or the count's): the meta and event 707, where the card counted.
pub(crate) fn say(aux: u16, why: &str) {
    let (looks, checks, mismatches, saved) = (LOOKS.load(Relaxed), CHECKS.load(Relaxed), MISMATCHES.load(Relaxed), SAVED.load(Relaxed));
    if looks == 0 && checks == 0 && aux == 0 {
        return;
    }
    let text = line(looks, saved, checks, mismatches, why);
    tracing::info!("{text}");
    crate::amd_speed::meta("amd.loading_count_on_card", &text);
    crate::amd_speed::event(EV_COUNT, aux, [u64::from(looks), saved, u64::from(checks), u64::from(mismatches)]);
}

/// The meta's text. Pure.
pub(crate) fn line(looks: u32, saved: u64, checks: u32, mismatches: u32, why: &str) -> String {
    format!(
        "loading picture ({SWITCH}): {looks} looks counted on the card, {:.1} MB not read back, {checks} checked, {mismatches} differed; {why}",
        saved as f64 / 1e6
    )
}

#[cfg(test)]
pub(crate) fn switch() -> &'static crate::amd_speed::Switch {
    &CARD_COUNT
}

#[cfg(all(test, windows))]
#[path = "card_count_tests.rs"]
mod tests;
