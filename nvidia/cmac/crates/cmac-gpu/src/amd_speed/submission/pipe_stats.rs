//! p07-s1 counter (speed plan section 2b, W0; 2026-12-26): the card's pipeline statistics per
//! render phase of the title and per list stretch, with the `OPTIONS9` mesh-statistics check.
//!
//! The question it answers (PLAN.md 2b row p07-s1, the p07-s2 gate of p07-s3): how many of the
//! primitives the translated mesh shaders export in each G-buffer phase (65-77) reach the
//! rasterizer and are rendered? The gap between primitives exported (`MSPrimitives`) and
//! primitives rendered (`CPrimitives`) is the share an early cull (p07-s3, `SV_CullPrimitive`)
//! could take away before the fixed-function stage; the gate wants it >= 30% in a phase.
//!
//! **What is recorded** [read in code]. A *stretch* is a run of the title's draws and dispatches
//! on one host list in one render phase (`crate::cardzones::scope`, by number through
//! `crate::cutdiag::phase_number`; 255 where no phase is named). At the bind of the first draw or
//! dispatch of a stretch ([`bind`], before the call is recorded) the stretch before it on the list
//! is ended (`EndQuery`) and a pipeline statistics query is begun on a slot of the list's own heap
//! (`BeginQuery`). The close of each title recording in the list (`crate::query::close`, which
//! every native close follows) ends the open one and resolves the slots ended since the last
//! resolve into a mapped read-back buffer, once (`ResolveQueryData`). Nothing waits: the reset of
//! the list (`crate::query::reset`, from `HostList::clear`, "only after the list's last submission
//! finished") reads them and adds each stretch to its phase. A slot the card never wrote (the
//! list was not run) still holds the mark the close put there and is counted as lost.
//!
//! **The `OPTIONS9` check.** Once a run, at the first heap: `MeshShaderPipelineStatsSupported`
//! decides the kind. Supported: `D3D12_QUERY_TYPE_PIPELINE_STATISTICS1` (14 counts, with
//! `ASInvocations`, `MSInvocations`, `MSPrimitives`). Not supported, or its heap refused: the plain
//! `PIPELINE_STATISTICS` (11 counts, no mesh counts; the line says so and the cull share is then
//! rendered of `CInvocations`). The answer is logged and given to the black box (851).
//!
//! **What it does not see** [read in code]: the host's compute lists (skipped: a stretch there has
//! no raster counts); work recorded between two binds of a stretch other than draws and
//! dispatches (clears, copies, the layer's own passes) is inside the stretch it falls in; a list
//! with more than [`SLOTS`] stretches counts the rest as unmeasured.
//!
//! **Cost.** With the counters on: one query pair and one resolve a stretch, recorded on the
//! graphics host lists. What a pipeline statistics Begin/End costs the AMD driver is not known
//! [estimate: an event write each, maybe a wait for the counters]; this is a measurement run's
//! counter, judged with that in mind. With [`w0::on`] off (`CMAC_AMD_W0_COUNTERS` unset, or any
//! card not AMD's, vendor 0x1002) each hook returns at its first test: no heap, no lock, no
//! command recorded, nothing said.
//!
//! Black box (codes of the `submission` lane):
//! - 808 `amd.w0.pipe_stats`, each window, one per G-buffer phase with stretches (aux the phase
//!   65-77), one for the other phases summed (aux 256) and one for all (aux 257) ([`payload`]),
//!   with the log line "pipeline stats phase N: ..." ([`text`]).
//! - 851 `amd.w0.pipe_stats_caps`, once a run: the `OPTIONS9` answer and the kind taken
//!   ([`caps_payload`]), with the log line "pipeline stats: ...".

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use super::super::w0::{self, Counter};

/// The window's code (`amd.w0.pipe_stats`).
pub const CODE: u16 = 808;
/// The once-a-run code (`amd.w0.pipe_stats_caps`).
pub const CODE_CAPS: u16 = 851;

/// Stretches a host list measures between two resets; more are counted as unmeasured.
pub const SLOTS: u32 = 64;

/// The counts of `D3D12_QUERY_DATA_PIPELINE_STATISTICS1`, in its order; the plain kind writes
/// the first [`PLAIN_WORDS`].
pub const WORDS: usize = 14;
/// The counts of `D3D12_QUERY_DATA_PIPELINE_STATISTICS`.
pub const PLAIN_WORDS: usize = 11;
const IA_PRIMITIVES: usize = 1;
const VS_INVOCATIONS: usize = 2;
const C_INVOCATIONS: usize = 5;
const C_PRIMITIVES: usize = 6;
const PS_INVOCATIONS: usize = 7;
const CS_INVOCATIONS: usize = 10;
const AS_INVOCATIONS: usize = 11;
const MS_INVOCATIONS: usize = 12;
const MS_PRIMITIVES: usize = 13;

/// The first word of a slot, put there by the close: a slot that still holds it was not run.
const UNWRITTEN: u64 = u64::MAX;

/// The G-buffer phases, each with its own line (PLAN.md p07-s1; `cardzones` AREA_PHASES 65-77).
pub const GBUFFER: std::ops::RangeInclusive<u8> = 65..=77;
/// The aux of the other phases' line and of the whole line.
pub const AUX_OTHERS: u16 = 256;
pub const AUX_ALL: u16 = 257;

/// The phase word of a list with no stretch open.
const NONE: u16 = 0x100;
/// Set in the phase word where the stretch could not be measured (no slot, no heap).
const UNMEASURED: u16 = 0x200;

/// Which query the card takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `PIPELINE_STATISTICS1`: mesh counts included.
    Mesh = 1,
    /// `PIPELINE_STATISTICS`: no mesh counts.
    Plain = 2,
    /// No heap could be made: nothing measured.
    None = 3,
}

impl Kind {
    /// Words a slot takes in the read-back.
    pub const fn words(self) -> usize {
        match self {
            Kind::Mesh => WORDS,
            _ => PLAIN_WORDS,
        }
    }
}

/// The kind, from the `OPTIONS9` answer (`mesh_supported`) and whether its heap was made. Pure.
pub const fn kind_for(mesh_supported: bool, mesh_heap: bool, plain_heap: bool) -> Kind {
    if mesh_supported && mesh_heap {
        Kind::Mesh
    } else if plain_heap {
        Kind::Plain
    } else {
        Kind::None
    }
}

/// What a bind does with the list's phase word `open` for a draw in `phase` with `used` of the
/// list's slots taken. Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The same stretch goes on.
    Same,
    /// End the open stretch (if `end`) and begin one in a new slot.
    Begin { end: bool },
    /// End the open stretch (if `end`); the new one is unmeasured (no slot).
    Unmeasured { end: bool },
}

pub const fn step(open: u16, phase: u8, used: u32, room: bool) -> Step {
    if open & 0x1FF == phase as u16 {
        return Step::Same;
    }
    let end = open & (NONE | UNMEASURED) == 0;
    if room && used < SLOTS { Step::Begin { end } } else { Step::Unmeasured { end } }
}

/// A host list's stretches (`crate::query::OnList::stats`). Empty until the counters' first bind
/// on the list.
#[derive(Debug)]
pub struct OnList {
    /// The phase of the stretch open now ([`NONE`]: none; [`UNMEASURED`] set: not measured).
    open: AtomicU16,
    /// Binds in the stretch open now.
    binds: AtomicU32,
    /// Something was begun since the last reset: close and reset have work.
    touched: AtomicBool,
    state: Mutex<Option<Slots>>,
}

impl Default for OnList {
    fn default() -> Self {
        Self { open: AtomicU16::new(NONE), binds: AtomicU32::new(0), touched: AtomicBool::new(false), state: Mutex::new(None) }
    }
}

impl OnList {
    /// Whether anything was begun on the list since its reset.
    pub fn touched(&self) -> bool {
        self.touched.load(Relaxed)
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Option<Slots>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A list's heap, read-back and what each slot was.
#[derive(Debug)]
struct Slots {
    heap: Option<windows::Win32::Graphics::Direct3D12::ID3D12QueryHeap>,
    _back: Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource>,
    data: *mut u64,
    /// Slots begun since the reset; those below `resolved` are resolved.
    used: u32,
    resolved: u32,
    /// The slot open now.
    open: Option<u32>,
    /// Per slot: its phase and the binds in it.
    meta: Vec<(u8, u32)>,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping of `_back`, written
// at a close (before the card runs the list) and read at the reset (after it has run).
unsafe impl Send for Slots {}

/// One phase's sums over a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sum {
    pub stretches: u64,
    /// Resolved but not written by the card (the list did not run).
    pub lost: u64,
    /// Not measured (no slot left, or no heap).
    pub unmeasured: u64,
    /// The title's binds in the measured stretches.
    pub binds: u64,
    pub counts: [u64; WORDS],
    /// The most primitives one stretch exported (mesh kind) or sent to the rasterizer (plain).
    pub most: u64,
}

impl Sum {
    fn add(&mut self, o: &Sum) {
        self.stretches += o.stretches;
        self.lost += o.lost;
        self.unmeasured += o.unmeasured;
        self.binds += o.binds;
        for (a, b) in self.counts.iter_mut().zip(o.counts) {
            *a += b;
        }
        self.most = self.most.max(o.most);
    }
}

/// The primitives a stretch put in front of the rasterizer's cull: exported by the mesh shaders
/// (mesh kind), else those the rasterizer took in. Pure.
pub const fn exported(kind: Kind, counts: &[u64; WORDS]) -> u64 {
    match kind {
        Kind::Mesh => counts[MS_PRIMITIVES],
        _ => counts[C_INVOCATIONS],
    }
}

/// Adds one landed slot (`words`, the read-back's words of one slot) of `phase` to `sums`. Pure.
pub fn landed(sums: &mut [Sum; 256], kind: Kind, phase: u8, binds: u32, words: &[u64]) {
    let s = &mut sums[usize::from(phase)];
    if words.first() == Some(&UNWRITTEN) {
        s.lost += 1;
        return;
    }
    let mut counts = [0u64; WORDS];
    for (c, w) in counts.iter_mut().zip(words) {
        *c = *w;
    }
    s.stretches += 1;
    s.binds += u64::from(binds);
    for (a, b) in s.counts.iter_mut().zip(counts) {
        *a += b;
    }
    s.most = s.most.max(exported(kind, &counts));
}

/// Each phase's sums since the last window.
static SUMS: Mutex<Option<Box<[Sum; 256]>>> = Mutex::new(None);
/// Stretches not measured, by phase (no read-back to wait for).
static UNMEASURED_BY_PHASE: [Counter; 256] = [const { Counter::new() }; 256];
/// The kind, decided at the first heap.
static KIND: OnceLock<Kind> = OnceLock::new();

/// Whether the counter runs: [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card). For
/// `crate::cardzones::phases_named` and `phased` (a hook), so the phases are named without
/// `CMAC_CARD_TIMES`.
#[inline]
pub fn on() -> bool {
    w0::on()
}

/// Whether a bind on a list counts: the counters on, and a list of the graphics host queue. Pure.
pub const fn counts(on: bool, on_compute: bool) -> bool {
    on && !on_compute
}

/// The render phase the title records on this thread (255: none named).
fn phase_now() -> u8 {
    crate::cutdiag::phase_number(crate::cardzones::scope()).unwrap_or(255)
}

/// At the bind of a title draw or dispatch on `list`, before its call is recorded (a hook in
/// `crate::draw`'s `bind_variant`): a stretch of another phase begins here. Nothing unless
/// [`w0::on`].
#[inline]
// (Called from `crate::draw` once the registry applies the hook in `exec/hooks/submission.md`.)
#[allow(dead_code)]
pub(crate) fn bind(list: &crate::host::HostList) {
    if !w0::on() {
        return;
    }
    bind_on(list);
}

#[cold]
#[inline(never)]
fn bind_on(list: &crate::host::HostList) {
    if !counts(true, list.on_compute()) {
        return;
    }
    let s = &list.queries().stats;
    let phase = phase_now();
    let open = s.open.load(Relaxed);
    if step(open, phase, 0, true) == Step::Same {
        s.binds.fetch_add(1, Relaxed);
        return;
    }
    let mut g = s.state();
    s.touched.store(true, Relaxed);
    let slots = g.get_or_insert_with(make);
    let step = step(open, phase, slots.used, slots.heap.is_some());
    let binds = s.binds.swap(1, Relaxed);
    match step {
        Step::Same => {}
        Step::Begin { end } => {
            if end {
                slots.end(list, binds);
            }
            slots.begin(list, phase);
            s.open.store(u16::from(phase), Relaxed);
        }
        Step::Unmeasured { end } => {
            if end {
                slots.end(list, binds);
            }
            UNMEASURED_BY_PHASE[usize::from(phase)].add(1);
            s.open.store(u16::from(phase) | UNMEASURED, Relaxed);
        }
    }
}

impl Slots {
    fn kind() -> Kind {
        KIND.get().copied().unwrap_or(Kind::None)
    }

    fn query_type() -> windows::Win32::Graphics::Direct3D12::D3D12_QUERY_TYPE {
        use windows::Win32::Graphics::Direct3D12::{D3D12_QUERY_TYPE_PIPELINE_STATISTICS, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1};
        if Self::kind() == Kind::Mesh { D3D12_QUERY_TYPE_PIPELINE_STATISTICS1 } else { D3D12_QUERY_TYPE_PIPELINE_STATISTICS }
    }

    fn begin(&mut self, list: &crate::host::HostList, phase: u8) {
        let Some(heap) = &self.heap else { return };
        let slot = self.used;
        self.used += 1;
        self.meta.push((phase, 0));
        // SAFETY: an open list and the list's own heap; no other of its slots is active.
        unsafe { list.list.BeginQuery(heap, Self::query_type(), slot) };
        self.open = Some(slot);
    }

    fn end(&mut self, list: &crate::host::HostList, binds: u32) {
        let Some(slot) = self.open.take() else { return };
        let Some(heap) = &self.heap else { return };
        if let Some(m) = self.meta.get_mut(slot as usize) {
            m.1 = binds;
        }
        // SAFETY: an open list; the slot begun on it.
        unsafe { list.list.EndQuery(heap, Self::query_type(), slot) };
    }

    /// The slots ended since the last resolve go into the read-back, each marked unwritten first.
    fn resolve(&mut self, list: &crate::host::HostList) {
        let Some(heap) = &self.heap else { return };
        let Some(back) = &self._back else { return };
        let (from, to) = (self.resolved, self.used);
        if to <= from {
            return;
        }
        let words = Self::kind().words();
        for slot in from..to {
            // SAFETY: inside the mapping (SLOTS slots of `words`); the card writes it only when the
            // list runs, after this close.
            unsafe { self.data.add(slot as usize * words).write_volatile(UNWRITTEN) };
        }
        // SAFETY: an open list; our heap and read-back buffer, slots begun and ended on this list.
        unsafe { list.list.ResolveQueryData(heap, Self::query_type(), from, to - from, back, u64::from(from) * words as u64 * 8) };
        self.resolved = to;
    }
}

/// A list's heap and read-back, and once a run the kind ([`caps`]).
fn make() -> Slots {
    let none = Slots { heap: None, _back: None, data: std::ptr::null_mut(), used: 0, resolved: 0, open: None, meta: Vec::new() };
    let Some(host) = crate::host::host_if_initialized() else { return none };
    let kind = *KIND.get_or_init(|| caps(&host.device));
    if kind == Kind::None {
        return none;
    }
    match heap(&host.device, kind) {
        Ok((heap, back, data)) => Slots {
            heap: Some(heap),
            _back: Some(back),
            data,
            used: 0,
            resolved: 0,
            open: None,
            meta: Vec::with_capacity(SLOTS as usize),
        },
        Err(e) => {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!(error = %e, "pipeline stats (p07-s1 counter): no heap for a list; its stretches are unmeasured"));
            none
        }
    }
}

fn heap_type(kind: Kind) -> windows::Win32::Graphics::Direct3D12::D3D12_QUERY_HEAP_TYPE {
    use windows::Win32::Graphics::Direct3D12::{D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1};
    if kind == Kind::Mesh { D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1 } else { D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS }
}

type Made = (
    windows::Win32::Graphics::Direct3D12::ID3D12QueryHeap,
    windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    *mut u64,
);

fn heap(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, kind: Kind) -> windows::core::Result<Made> {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    let mut heap: Option<ID3D12QueryHeap> = None;
    let mut back: Option<ID3D12Resource> = None;
    let mut data = std::ptr::null_mut();
    let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(SLOTS) * kind.words() as u64 * 8,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    // SAFETY: plain object creation; the read-back stays mapped (read after the lists that
    // resolve into it have run).
    unsafe {
        let _making = crate::releases::making();
        device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: heap_type(kind), Count: SLOTS, NodeMask: 0 }, &mut heap)?;
        device.CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)?;
        back.as_ref().ok_or_else(windows::core::Error::empty)?.Map(0, None, Some(&mut data))?;
    }
    let back = back.ok_or_else(windows::core::Error::empty)?;
    crate::hostmem::committed(crate::hostmem::Pool::ReadBack, &readback, &back);
    crate::host::name(&back, || "pipeline stats (p07-s1 counter) results".into());
    Ok((heap.ok_or_else(windows::core::Error::empty)?, back, data.cast()))
}

/// Once a run: the `OPTIONS9` answer, and the kind the card takes (a heap of each tried).
fn caps(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Kind {
    use windows::Win32::Graphics::Direct3D12::*;
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS9::default();
    // SAFETY: a plain query into a structure of the size given.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS9,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS9>() as u32,
        )
    };
    let supported = asked.is_ok() && options.MeshShaderPipelineStatsSupported.as_bool();
    let try_heap = |kind: Kind| {
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: plain object creation, let go at once.
        unsafe { device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: heap_type(kind), Count: 1, NodeMask: 0 }, &mut heap) }.is_ok()
            && heap.is_some()
    };
    let mesh_heap = supported && try_heap(Kind::Mesh);
    let kind = kind_for(supported, mesh_heap, mesh_heap || try_heap(Kind::Plain));
    tracing::info!("{}", caps_text(asked.is_ok(), supported, kind));
    if mudskipper_blackbox::running() {
        super::super::event(CODE_CAPS, 0, caps_payload(asked.is_ok(), supported, kind));
    }
    kind
}

/// The caps line. Pure.
pub fn caps_text(read: bool, supported: bool, kind: Kind) -> String {
    let options = if read {
        format!("OPTIONS9 MeshShaderPipelineStatsSupported {supported}")
    } else {
        "the card's OPTIONS9 could not be read".to_owned()
    };
    let taken = match kind {
        Kind::Mesh => "PIPELINE_STATISTICS1 (mesh counts) per stretch",
        Kind::Plain => "PIPELINE_STATISTICS (no mesh counts: the cull share is of the rasterizer's input) per stretch",
        Kind::None => "no pipeline statistics heap: nothing measured",
    };
    format!("pipeline stats: {options}; {taken}, {SLOTS} stretches a list (p07-s1 counter, CMAC_AMD_W0_COUNTERS)")
}

/// The caps event's words (851): p0 = OPTIONS9 read | supported<<8 | kind<<16; p1 = SLOTS. Pure.
pub const fn caps_payload(read: bool, supported: bool, kind: Kind) -> [u64; 4] {
    [read as u64 | (supported as u64) << 8 | (kind as u64) << 16, SLOTS as u64, 0, 0]
}

/// Before a title recording's close records the rest (`crate::query::close`): the open stretch
/// ends and the slots ended are resolved. Nothing on a list never touched.
pub(crate) fn close(list: &crate::host::HostList) {
    let s = &list.queries().stats;
    if !s.touched() {
        return;
    }
    let mut g = s.state();
    if let Some(slots) = g.as_mut() {
        slots.end(list, s.binds.swap(0, Relaxed));
        slots.resolve(list);
    }
    s.open.store(NONE, Relaxed);
}

/// At the list's reset (`crate::query::reset`, after its last submission finished): each
/// resolved stretch goes to its phase's sums; the slots are free. Nothing on a list never touched.
pub(crate) fn reset(list: &crate::host::HostList) {
    let s = &list.queries().stats;
    // (A load first: off, and on a list never touched, the reset writes no atomic.)
    if !s.touched() || !s.touched.swap(false, Relaxed) {
        return;
    }
    s.open.store(NONE, Relaxed);
    s.binds.store(0, Relaxed);
    let mut g = s.state();
    let Some(slots) = g.as_mut() else { return };
    let kind = Slots::kind();
    let words = kind.words();
    if slots.resolved > 0 && !slots.data.is_null() {
        let mut sums = SUMS.lock().unwrap_or_else(|e| e.into_inner());
        let sums = sums.get_or_insert_with(|| Box::new([Sum::default(); 256]));
        for (slot, &(phase, binds)) in slots.meta.iter().enumerate().take(slots.resolved as usize) {
            let mut read = [0u64; WORDS];
            for (i, w) in read.iter_mut().enumerate().take(words) {
                // SAFETY: inside the mapping; the list has run (or not: then the mark is there).
                *w = unsafe { slots.data.add(slot * words + i).read_volatile() };
            }
            landed(sums, kind, phase, binds, &read[..words]);
        }
    }
    slots.used = 0;
    slots.resolved = 0;
    slots.open = None;
    slots.meta.clear();
}

/// A window's sums: G-buffer phases each, the others summed, all. Taken.
fn take() -> Option<(Vec<(u16, Sum)>, Kind)> {
    let mut sums = SUMS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_else(|| Box::new([Sum::default(); 256]));
    for (p, c) in UNMEASURED_BY_PHASE.iter().enumerate() {
        sums[p].unmeasured += c.take();
    }
    let rows = rows(&sums);
    if rows.is_empty() { None } else { Some((rows, Slots::kind())) }
}

/// The window's rows: each G-buffer phase with anything in it (aux its number), the others
/// summed ([`AUX_OTHERS`]) and all ([`AUX_ALL`]). Pure.
pub fn rows(sums: &[Sum; 256]) -> Vec<(u16, Sum)> {
    let mut rows = Vec::new();
    let mut others = Sum::default();
    let mut all = Sum::default();
    for (p, s) in sums.iter().enumerate() {
        if *s == Sum::default() {
            continue;
        }
        all.add(s);
        if GBUFFER.contains(&(p as u8)) {
            rows.push((p as u16, *s));
        } else {
            others.add(s);
        }
    }
    if others != Sum::default() {
        rows.push((AUX_OTHERS, others));
    }
    if all != Sum::default() {
        rows.push((AUX_ALL, all));
    }
    rows
}

fn a_frame(v: u64, frames: f64) -> u64 {
    (v as f64 / frames.max(1.0)).round() as u64
}

fn x10(v: u64, frames: f64) -> u64 {
    (v as f64 * 10.0 / frames.max(1.0)).round() as u64
}

/// The share of exported primitives rendered, in tenths of a percent (1000: all; 0 with none).
pub fn rendered_permille(kind: Kind, s: &Sum) -> u64 {
    let of = exported(kind, &s.counts);
    if of == 0 { 0 } else { (s.counts[C_PRIMITIVES] as f64 * 1000.0 / of as f64).round() as u64 }
}

/// The window's event words (808), each a frame (saturating). Pure.
/// p0 = stretches x10 | lost x10 <<16 | unmeasured x10 <<32 | kind <<48;
/// p1 = MSPrimitives | MSInvocations <<32; p2 = CInvocations | CPrimitives <<32;
/// p3 = PSInvocations | rendered of exported in tenths of a percent <<32.
pub fn payload(kind: Kind, s: &Sum, frames: f64) -> [u64; 4] {
    use mudskipper_blackbox::payload::{pack_u16x4, pack_u32x2};
    let f = |i: usize| a_frame(s.counts[i], frames);
    [
        pack_u16x4(x10(s.stretches, frames), x10(s.lost, frames), x10(s.unmeasured, frames), kind as u64),
        pack_u32x2(f(MS_PRIMITIVES), f(MS_INVOCATIONS)),
        pack_u32x2(f(C_INVOCATIONS), f(C_PRIMITIVES)),
        pack_u32x2(f(PS_INVOCATIONS), rendered_permille(kind, s)),
    ]
}

/// The window's log line for one row. Pure.
pub fn text(aux: u16, kind: Kind, s: &Sum, frames: f64) -> String {
    let n = |v: u64| v as f64 / frames.max(1.0);
    let c = |i: usize| n(s.counts[i]);
    let what = match aux {
        AUX_OTHERS => "other phases".to_owned(),
        AUX_ALL => "all phases".to_owned(),
        255 => "no phase named".to_owned(),
        p => format!("phase {p}"),
    };
    let geometry = match kind {
        Kind::Mesh => format!(
            "mesh: {:.0} amplification, {:.0} mesh invocations, {:.0} primitives exported a frame; ",
            c(AS_INVOCATIONS),
            c(MS_INVOCATIONS),
            c(MS_PRIMITIVES)
        ),
        _ => "mesh: not counted on this card; ".to_owned(),
    };
    format!(
        "pipeline stats {what}: {:.1} stretches a frame ({:.1} lost, {:.1} unmeasured), {:.1} draws and dispatches a frame; \
         {geometry}raster: {:.0} in, {:.0} rendered a frame ({:.1}% of {}); pixels {:.0}, vertices {:.0}, input primitives {:.0}, \
         compute {:.0} a frame; most in one stretch {} (p07-s1 counter, CMAC_AMD_W0_COUNTERS)",
        n(s.stretches) ,
        n(s.lost),
        n(s.unmeasured),
        n(s.binds),
        c(C_INVOCATIONS),
        c(C_PRIMITIVES),
        rendered_permille(kind, s) as f64 / 10.0,
        if kind == Kind::Mesh { "exported" } else { "the raster's input" },
        c(PS_INVOCATIONS),
        c(VS_INVOCATIONS),
        c(IA_PRIMITIVES),
        c(CS_INVOCATIONS),
        s.most,
    )
}

/// Every window (`host::copylane::window`): the rows to the black box (808) and the log. Nothing
/// unless [`w0::on`].
pub fn window(frames: f64) {
    if !w0::on() {
        return;
    }
    let Some((rows, kind)) = take() else { return };
    if frames <= 0.0 {
        return;
    }
    let aux_frames = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u64;
    for (aux, s) in &rows {
        // (aux holds the phase, 256 the others, 257 all; every word is already a frame's.)
        super::super::event(CODE, *aux, payload(kind, s, frames));
        tracing::info!(frames = aux_frames, "{}", text(*aux, kind, s, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::payload::{unpack_u16x4, unpack_u32x2};

    #[test]
    fn off_and_on_another_card_a_bind_close_and_reset_record_nothing() {
        // The NVIDIA / off path: no switch (this test sets none), any card: nothing counts and the
        // list gets no command, no heap and no state.
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!on());
                let (list, log) = crate::host::pix_test_support::mock_host_list();
                let before = list.list.commands();
                for _ in 0..3 {
                    bind(&list);
                }
                close(&list);
                reset(&list);
                assert_eq!(list.list.commands(), before);
                assert!(!list.queries().stats.touched());
                assert!(list.queries().stats.state().is_none());
                assert_eq!(list.queries().stats.open.load(Relaxed), NONE);
                log.assert_no_failures();
                window(100.0);
            });
        }
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(!counts(false, false));
        assert!(!counts(true, true));
        assert!(counts(true, false));
    }

    #[test]
    fn a_stretch_begins_where_the_phase_changes_and_ends_where_it_did() {
        assert_eq!(step(NONE, 65, 0, true), Step::Begin { end: false });
        assert_eq!(step(65, 65, 3, true), Step::Same);
        assert_eq!(step(65, 69, 3, true), Step::Begin { end: true });
        assert_eq!(step(65, 69, SLOTS, true), Step::Unmeasured { end: true });
        assert_eq!(step(65, 69, 0, false), Step::Unmeasured { end: true });
        assert_eq!(step(69 | UNMEASURED, 69, SLOTS, true), Step::Same);
        assert_eq!(step(69 | UNMEASURED, 70, SLOTS, true), Step::Unmeasured { end: false });
        assert_eq!(step(NONE, 255, 0, true), Step::Begin { end: false });
    }

    #[test]
    fn the_kind_follows_options9_and_the_heaps() {
        assert_eq!(kind_for(true, true, true), Kind::Mesh);
        assert_eq!(kind_for(true, false, true), Kind::Plain);
        assert_eq!(kind_for(false, false, true), Kind::Plain);
        assert_eq!(kind_for(false, false, false), Kind::None);
        assert_eq!(Kind::Mesh.words(), 14);
        assert_eq!(Kind::Plain.words(), 11);
        assert_eq!(size_of::<windows::Win32::Graphics::Direct3D12::D3D12_QUERY_DATA_PIPELINE_STATISTICS1>(), WORDS * 8);
        assert_eq!(size_of::<windows::Win32::Graphics::Direct3D12::D3D12_QUERY_DATA_PIPELINE_STATISTICS>(), PLAIN_WORDS * 8);
        let p = caps_payload(true, true, Kind::Mesh);
        assert_eq!(p[0], 1 | 1 << 8 | 1 << 16);
        assert!(caps_text(true, false, Kind::Plain).contains("MeshShaderPipelineStatsSupported false"));
    }

    #[test]
    fn landed_slots_add_to_their_phase_and_unwritten_ones_are_lost() {
        let mut sums = Box::new([Sum::default(); 256]);
        let mut a = [0u64; WORDS];
        a[MS_PRIMITIVES] = 1000;
        a[MS_INVOCATIONS] = 40;
        a[C_INVOCATIONS] = 900;
        a[C_PRIMITIVES] = 600;
        a[PS_INVOCATIONS] = 5000;
        landed(&mut sums, Kind::Mesh, 69, 12, &a);
        let mut b = a;
        b[MS_PRIMITIVES] = 3000;
        b[C_PRIMITIVES] = 1400;
        landed(&mut sums, Kind::Mesh, 69, 8, &b);
        let mut lost = [0u64; WORDS];
        lost[0] = UNWRITTEN;
        landed(&mut sums, Kind::Mesh, 69, 5, &lost);
        landed(&mut sums, Kind::Mesh, 7, 1, &a);
        let s = sums[69];
        assert_eq!((s.stretches, s.lost, s.binds, s.most), (2, 1, 20, 3000));
        assert_eq!(s.counts[MS_PRIMITIVES], 4000);
        assert_eq!(rendered_permille(Kind::Mesh, &s), 500);
        // The plain kind has 11 words and its share is of the raster's input.
        let mut plain = Box::new([Sum::default(); 256]);
        landed(&mut plain, Kind::Plain, 65, 1, &a[..PLAIN_WORDS]);
        assert_eq!(plain[65].most, 900);
        assert_eq!(rendered_permille(Kind::Plain, &plain[65]), 667);

        let rows = rows(&sums);
        let auxes: Vec<u16> = rows.iter().map(|r| r.0).collect();
        assert_eq!(auxes, vec![69, AUX_OTHERS, AUX_ALL]);
        assert_eq!(rows[2].1.stretches, 3);
        let p = payload(Kind::Mesh, &s, 10.0);
        assert_eq!(unpack_u16x4(p[0]), [2, 1, 0, 1]);
        assert_eq!(unpack_u32x2(p[1]), [400, 8]);
        assert_eq!(unpack_u32x2(p[2]), [180, 200]);
        assert_eq!(unpack_u32x2(p[3]), [1000, 500]);
        let line = text(69, Kind::Mesh, &s, 10.0);
        assert!(line.starts_with("pipeline stats phase 69: 0.2 stretches a frame"), "{line}");
        assert!(line.contains("400 primitives exported a frame"), "{line}");
        assert!(line.contains("50.0% of exported"), "{line}");
        assert!(text(AUX_ALL, Kind::Plain, &s, 10.0).contains("mesh: not counted on this card"));
    }

    #[test]
    fn an_empty_window_has_no_rows() {
        assert!(rows(&[Sum::default(); 256]).is_empty());
    }
}
