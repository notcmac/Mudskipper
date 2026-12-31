//! The phase-82 copy of N+1's depth and motion (and surfaces for M3), the motion-target check
//! (interfaces §1.7, L10).
//!
//! - [`velocity_pass`] (`draw.rs`, phase 81's full-screen velocity pass) learns the title's motion target (the
//!   pass's render target 0) and the depth view bound with it, if any.
//! - [`at_dispatch`] (`dlssfg::dispatched`, the upscaler's dispatch) compares them with the upscaler's depth and
//!   motion slots. A motion target is used only once a dispatch has named it (it is "proven"); any mismatch forgets
//!   every proof until the next match. Counted for event 1008 (`mudvision_target`).
//! - [`dispatch_details`] (beside [`at_dispatch`]) keeps what the slides need of the dispatch: the motion scale
//!   (as Streamline has it, over the vectors' size), whether depth is inverted, and the upscaler's depth texture
//!   (used when the velocity pass has no depth view bound).
//! - [`record_copy`] (`host.rs` submit, graphics queue, in our own list placed after the last list holding phase-82
//!   work) copies N+1's motion and depth into ring slot `id % 2` of our [`Copies`], bracketing the title's textures
//!   with `crate::barriers::bracket` from and back to the layouts the submitted lists left them in.
//! - [`copied`] (the list's group signal) marks the slot ready; [`next_motion`] hands it to the slides.
//!
//! Guards (review 1): the slots are remade only when motion, depth or the surfaces (size, format, samples) read the
//! same on two frames in a row ([`plan`]), and nothing is copied into slots made for other descriptions; surfaces
//! not at the depth's size are not taken ([`surfaces_fit`]); a slot already holding frame `id` is never written
//! again ([`may_write`]); the slides' `render` is the size the vectors refer to, refused where depth's used part
//! differs ([`used_size`]). Skips go to 1008 aux 1 (again, sizes, surfaces dropped, remake/wait).
//!
//! Nothing here runs unless `mudvision::on()` (AMD only, off by default): every entry point returns at once when
//! off, and with the master off no hook calls in.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATES, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::core::Interface;

use super::frame::{FrameId, Sent};
use crate::object::This;
use crate::resource::HostTexture;

/// The state our textures rest in between lists: what the slides' shaders read on any queue (as GDFG's input
/// copies, `dlssfg` `INPUT_REST`).
const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
/// How often event 1008 is sent.
const WINDOW: Duration = Duration::from_secs(5);
/// Motion targets kept as proven (a title may ping-pong two).
const PROVEN: usize = 4;

/// The title resources slides read, learned per run.
#[allow(dead_code)] // (A snapshot for diagnostics: `depth` and `surfaces` are not read yet.)
pub(crate) struct Targets {
    pub motion: Option<ID3D12Resource>,
    pub depth: Option<ID3D12Resource>,
    /// M3 fill: albedo, normal (G-buffer MRT 0/1).
    pub surfaces: Vec<ID3D12Resource>,
}

/// The pure part of the target check: which motion targets a dispatch proved, and the 1008 counts.
#[derive(Default, Debug)]
struct Verdicts {
    /// Host pointers of motion targets an upscaler dispatch named (newest last).
    proven: Vec<usize>,
    /// The last dispatch disagreed with the velocity pass.
    mismatch: bool,
    motion_matches: u64,
    depth_matches: u64,
    cut_at_phase: u64,
    frames: u64,
}

impl Verdicts {
    /// A dispatch named `fsr_motion`/`fsr_depth` (host pointers) while the velocity pass last bound
    /// `seen_motion`/`seen_depth`. Depth matches where the depth the copy would use is the dispatch's: the
    /// velocity pass's when it had one bound, else the dispatch's own (adopted).
    fn dispatch(&mut self, seen_motion: Option<usize>, seen_depth: Option<usize>, fsr_motion: usize, fsr_depth: usize) {
        self.frames += 1;
        let motion = seen_motion == Some(fsr_motion);
        let depth = seen_depth.is_none_or(|d| d == fsr_depth);
        self.motion_matches += u64::from(motion);
        self.depth_matches += u64::from(depth);
        self.mismatch = !(motion && depth);
        if self.mismatch {
            self.proven.clear();
        } else if !self.proven.contains(&fsr_motion) {
            if self.proven.len() >= PROVEN {
                self.proven.remove(0);
            }
            self.proven.push(fsr_motion);
        }
    }

    /// Whether `motion` may be copied now: proven, and the last dispatch agreed.
    fn copy_ok(&self, motion: usize) -> bool {
        !self.mismatch && self.proven.contains(&motion)
    }

    /// The window's 1008 fields, reset.
    fn take(&mut self) -> [u64; 4] {
        let p = [self.motion_matches, self.depth_matches, self.cut_at_phase, self.frames];
        self.motion_matches = 0;
        self.depth_matches = 0;
        self.cut_at_phase = 0;
        self.frames = 0;
        p
    }
}

/// What the dispatch tells the slides.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Details {
    /// Motion value → UV offset (the vectors' scale over their size; a scale of 0 is 1).
    scale: [f32; 2],
    inverted: bool,
    /// The size the motion vectors refer to (the used part of the motion texture): the render size, or the
    /// upscale size when the vectors are at the output.
    vectors_size: [u32; 2],
    /// The used part of the depth texture (always the render size).
    depth_size: [u32; 2],
}

fn details_of(vectors_scale: [f32; 2], vectors_size: [u32; 2], depth_size: [u32; 2], inverted: bool) -> Details {
    let one = |v: f32| if v == 0.0 { 1.0 } else { v };
    Details {
        scale: [
            one(vectors_scale[0]) / vectors_size[0].max(1) as f32,
            one(vectors_scale[1]) / vectors_size[1].max(1) as f32,
        ],
        inverted,
        vectors_size,
        depth_size,
    }
}

/// The size the slide addresses N+1's motion and depth at (`render_size`): the part of the motion texture the
/// vectors refer to, at most the texture. None where the depth's used part is another size (the shader reads both
/// at one size: with the vectors at the output and depth at the render size, depth reads past its used part), or
/// where a size is 0. `motion_tex`/`depth_tex`: our copies' (the title's) texture sizes.
fn used_size(d: &Details, motion_tex: [u32; 2], depth_tex: [u32; 2]) -> Option<[u32; 2]> {
    let min = |a: [u32; 2], b: [u32; 2]| [a[0].min(b[0]), a[1].min(b[1])];
    let render = min(d.vectors_size, motion_tex);
    let depth = min(d.depth_size, depth_tex);
    (!render.contains(&0) && render == depth).then_some(render)
}

/// The ring slot of frame `id` with `depth` slots in use.
fn slot_of(id: FrameId, depth: usize) -> usize {
    (id.0 % depth.max(1) as u64) as usize
}

/// The slots made: 2 (N+1's and N+2's copies), 3 with the card grid's picture ring (`present::ring_wanted`), whose
/// slides of N may still be sent after N+2's present, so N+1's copy must outlive N+3's (written into slot N % 3).
const MOST_SLOTS: usize = 3;
fn depth_wanted() -> usize {
    if super::present::ring_wanted() { MOST_SLOTS } else { 2 }
}

/// Whether the picture ring may run on these copies: none made yet, or made 3 deep.
pub(crate) fn ring_safe() -> bool {
    let c = copies_lock();
    c.made_for.is_none() || c.depth >= MOST_SLOTS
}

/// What matters of a title texture's description to a copy of the whole resource.
type TexKey = (u64, u32, i32, u16, u16, u32);

fn key_of(desc: &D3D12_RESOURCE_DESC) -> TexKey {
    (desc.Width, desc.Height, desc.Format.0, desc.DepthOrArraySize, desc.MipLevels, desc.SampleDesc.Count)
}

/// What a set of copies is made for: motion, depth and (with FILL) the surfaces, each a [`TexKey`].
#[derive(Clone, Debug, PartialEq)]
struct Key {
    motion: TexKey,
    depth: TexKey,
    surfaces: Vec<TexKey>,
}

/// The surfaces a copy may take: two, single-sampled, at the depth's size (the G-buffer is drawn with that depth;
/// another MRT set, or one remade at another size, is not taken). Else none (the fill then has nothing).
fn surfaces_fit(depth: &TexKey, surfaces: &[TexKey]) -> bool {
    surfaces.len() == 2 && surfaces.iter().all(|s| s.0 == depth.0 && s.1 == depth.1 && s.5 == 1)
}

/// What [`record_copy`] does with the copies made for `made_for` when the title's textures read `now`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// Copy; with the surfaces when `surfaces`.
    Copy { surfaces: bool },
    /// Motion or depth changed once: nothing copied; remade if the next frame reads the same.
    Wait,
    /// Seen on two frames in a row: remake for `now` (used from the next frame).
    Remake,
    /// A remake for `now` failed: not tried again until something changes.
    Failed,
}

/// Pure: a change must hold for two frames before the slots are remade (a title switching between two MRT sets
/// would otherwise make textures every frame). Surfaces alone changed: motion and depth are still copied.
fn plan(made_for: Option<&Key>, pending: &mut Option<Key>, failed_for: Option<&Key>, now: &Key) -> Plan {
    if made_for == Some(now) {
        *pending = None;
        return Plan::Copy { surfaces: !now.surfaces.is_empty() };
    }
    if failed_for == Some(now) {
        return Plan::Failed;
    }
    let same_inputs = made_for.is_some_and(|m| m.motion == now.motion && m.depth == now.depth);
    if pending.as_ref() == Some(now) {
        *pending = None;
        return Plan::Remake;
    }
    *pending = Some(now.clone());
    if same_inputs { Plan::Copy { surfaces: false } } else { Plan::Wait }
}

/// What was learned, with the host copies the barriers need.
struct Learned {
    motion: Option<Arc<HostTexture>>,
    /// The velocity pass's depth view, if one was bound.
    depth: Option<Arc<HostTexture>>,
    /// The upscaler's depth (`dispatch_details`), used when the velocity pass has none.
    fsr_depth: Option<Arc<HostTexture>>,
    /// The G-buffer's first two targets (M3 fill).
    surfaces: Vec<Arc<HostTexture>>,
    /// The last set of two or more targets with depth (`gbuffer_targets`), adopted at the velocity pass.
    last_mrt: Vec<Arc<HostTexture>>,
    details: Option<Details>,
    verdicts: Verdicts,
    window_from: Option<Instant>,
}

/// Nothing learned.
const LEARNED_NONE: Learned = Learned {
    motion: None,
    depth: None,
    fsr_depth: None,
    surfaces: Vec::new(),
    last_mrt: Vec::new(),
    details: None,
    verdicts: Verdicts {
        proven: Vec::new(),
        mismatch: false,
        motion_matches: 0,
        depth_matches: 0,
        cut_at_phase: 0,
        frames: 0,
    },
    window_from: None,
};

fn learned() -> MutexGuard<'static, Learned> {
    static LEARNED: Mutex<Learned> = Mutex::new(LEARNED_NONE);
    LEARNED.lock().unwrap_or_else(|e| e.into_inner())
}

fn ptr(t: &Arc<HostTexture>) -> usize {
    t.texture.as_raw() as usize
}

/// The title resources learned so far (host textures).
#[allow(dead_code)] // (A snapshot for diagnostics; no caller yet.)
pub(crate) fn targets() -> Targets {
    let l = learned();
    Targets {
        motion: l.motion.as_ref().map(|t| t.texture.clone()),
        depth: l.depth.as_ref().or(l.fsr_depth.as_ref()).map(|t| t.texture.clone()),
        surfaces: l.surfaces.iter().map(|t| t.texture.clone()).collect(),
    }
}

/// draw.rs `velocity_camera` site (phase 81's full-screen pass): its render target 0 and depth view's title
/// resources, and the G-buffer's targets if the caller has them (else the last MRT set seen is adopted with
/// FILL). L10 interface note: title handles (`This`), so the barriers' host copies are at hand.
pub(crate) fn velocity_pass(rt0: This, depth: Option<This>, gbuffer_rts: &[This]) {
    if !super::on() {
        return;
    }
    let Some(motion) = crate::resource::host_copy(rt0) else { return };
    let depth = depth.and_then(crate::resource::host_copy);
    let mut l = learned();
    if l.motion.as_ref().map(ptr) != Some(ptr(&motion)) {
        tracing::debug!(motion = ptr(&motion), depth = ?depth.as_ref().map(ptr), "Mud-Vision: the velocity pass's targets");
    }
    l.motion = Some(motion);
    l.depth = depth;
    if super::config().fill {
        let given: Vec<_> = gbuffer_rts.iter().filter_map(|&t| crate::resource::host_copy(t)).take(2).collect();
        l.surfaces = if given.len() == 2 { given } else { l.last_mrt.clone() };
    }
}

/// draw.rs `set_targets` (only with the master and FILL on): a set of two or more targets with a depth view, the
/// G-buffer's shape; the newest one before the velocity pass is taken as its surfaces (M3 fill).
pub(crate) fn gbuffer_targets(targets: &[This]) {
    if targets.len() < 2 {
        return;
    }
    let set: Vec<_> = targets.iter().take(2).filter_map(|&t| crate::resource::host_copy(t)).collect();
    if set.len() == 2 {
        learned().last_mrt = set;
    }
}

/// dlssfg::dispatched (the upscaler's dispatch): FSR's slot 1 (depth) and slot 2 (motion) host textures. Compared
/// with what velocity_pass saw; counts for 1008 (motion_matches_fsr, depth_matches_fsr, cut_at_phase, frames).
pub(crate) fn at_dispatch(depth: &ID3D12Resource, motion: &ID3D12Resource, render: [u32; 2]) {
    if !super::on() {
        return;
    }
    let now = Instant::now();
    let send = {
        let mut l = learned();
        let seen_motion = l.motion.as_ref().map(ptr);
        let seen_depth = l.depth.as_ref().map(ptr);
        l.verdicts.dispatch(seen_motion, seen_depth, motion.as_raw() as usize, depth.as_raw() as usize);
        if l.verdicts.mismatch && l.verdicts.frames == 1 {
            tracing::warn!(?render, "Mud-Vision: the velocity pass's targets are not the upscaler's (first dispatch)");
        }
        let from = *l.window_from.get_or_insert(now);
        (now.duration_since(from) >= WINDOW).then(|| {
            l.window_from = Some(now);
            l.verdicts.take()
        })
    };
    if let Some(p) = send {
        super::events::emit(super::events::TARGET, 0, p);
        say_skips();
    }
}

/// Beside [`at_dispatch`] in `dlssfg::dispatched` (L10 interface note: an addition, not in §1.7): the motion scale,
/// depth inversion and the upscaler's depth texture (used when the velocity pass binds no depth view).
pub(crate) fn dispatch_details(d: &crate::dlssfg::Dispatched) {
    if !super::on() {
        return;
    }
    let size = if d.vectors_at_output { d.upscale } else { d.render };
    let details = details_of(d.vectors_scale, size, d.render, d.depth_inverted);
    let fsr_depth = crate::resource::host_copy(d.depth);
    let mut l = learned();
    l.details = Some(details);
    if fsr_depth.is_some() {
        l.fsr_depth = fsr_depth;
    }
}

/// One slot of our copies.
#[derive(Default)]
struct Slot {
    depth: Option<ID3D12Resource>,
    motion: Option<ID3D12Resource>,
    surfaces: Vec<ID3D12Resource>,
    /// The frame whose copy the slot holds (recorded; `ready` once its group signalled).
    frame: Option<FrameId>,
    ready: Option<Sent>,
    /// `frame`'s copy took the surfaces too (not when only the surfaces changed and a remake is pending).
    surfaces_copied: bool,
}

/// A copy of a frame's own phase-82 depth (STEADY's GLASS), shared with every slide that binds it: a slide's clone (its
/// lease, [`hold_for_list`]) is let go only once the list it was recorded into has run, behind that list's own signal.
/// Its bytes are counted in `memory::made` while it lives and taken off when the last holder lets it go.
pub(crate) struct OwnTex(ID3D12Resource, u64);
// SAFETY: D3D12 resources are free-threaded; an `OwnTex` is only cloned, named in lists and dropped.
unsafe impl Send for OwnTex {}
unsafe impl Sync for OwnTex {}

impl Drop for OwnTex {
    fn drop(&mut self) {
        super::memory::freed(self.1);
    }
}

/// One slot of the own-depth ring: N's own depth for N's slides, apart from the N+1 slots (written again by N + the
/// slots in use while a slide of N may still wait at its gate: up to the card grid's hold or its 500 ms watchdog).
struct OwnSlot {
    tex: Arc<OwnTex>,
    frame: Option<FrameId>,
    ready: Option<Sent>,
    /// The size the slides addressed the copy at when it was recorded (the last dispatch's [`used_size`]).
    render: Option<[u32; 2]>,
}

impl OwnSlot {
    /// A slide still holds it (a lease not yet let go).
    fn leased(&self) -> bool {
        Arc::strong_count(&self.tex) > 1
    }
}

/// Own-depth slots no copy may take for `depth` N+1 slots in use (the frames whose slides may still be recorded:
/// [`own_pick`]'s `late`; the ring is [`own_ring_len`], with spares): one more. N's slides may still be recorded until N + depth's present
/// (with the picture ring, 3: until N+3's, `present` / `ring_reused`), and N + depth's phase-82 copy comes before that
/// present, so it must find a slot other than N's: N, ..., N + depth - 1 and one free. (Without the ring, 2: N's
/// slides go before N+1's present, so 3 is one to spare.) Pure.
fn own_slots(depth: usize) -> usize {
    depth.max(1) + 1
}

/// Own slots made beyond [`own_slots`]: a slide's lease is let go only behind its list's signal, and that list runs
/// up to the card's lag (p95 ~40 ms, 1-3 title frames) after N + depth's present. With [`own_slots`] alone the one slot
/// old enough for frame id's copy is id - [`own_slots`]'s, so a lease still held there skipped id's copy (1008 aux 2
/// `size_or_all_held`): id's slide 2 lost GLASS, HALO, GAPS, SURFACE and STAY (the 12-30 flight's quad 594: the leaf
/// speckles back on one steady quad, 4 copies skipped in that window).
const OWN_SPARE: usize = 2;

/// The own ring's length for `depth` N+1 slots: [`own_slots`] (the frames whose slides may still be recorded, the
/// `late` of [`own_pick`]) and [`OWN_SPARE`] for leases still held. Pure.
fn own_ring_len(depth: usize) -> usize {
    own_slots(depth) + OWN_SPARE
}

/// Title frames a retired own ring is kept at most while a copy into it was recorded and never signalled (its
/// submission failed or never came): past every frame the title's lists can be behind the submit thread.
const UNSIGNALLED_FRAMES: u64 = 16;

/// An N+1 copy set a remake or reset replaced, kept until every copy recorded into it (in the title's lists) has
/// finished on the card ([`own_ring_free`], as an own ring), then handed to `Presenting::retire` for our lists that
/// may still read it ([`forget_retired`]).
struct RetiredSet {
    slots: [Slot; MOST_SLOTS],
    /// [`Copies::frames`] when it was retired.
    at: u64,
}

/// An own ring a remake or reset replaced, kept until every copy recorded into it (in the title's lists, on the
/// graphics queue, not behind our fence) has finished on the card ([`own_ring_free`]).
struct RetiredOwn {
    slots: Vec<OwnSlot>,
    /// [`Copies::frames`] when it was retired.
    at: u64,
}

/// Our textures (ring of 2 slots, 3 with the picture ring, × {depth, motion} made like the title's (same size and format, so a whole-resource
/// copy holds), at render size; + surfaces with FILL), resting in a shader-readable state.
pub(crate) struct Copies {
    slots: [Slot; MOST_SLOTS],
    /// The slots in use (made at the last remake): [`slot_of`].
    depth: usize,
    made_for: Option<Key>,
    /// A key seen once that differs from `made_for` ([`plan`]).
    pending: Option<Key>,
    /// The key a remake last failed for ([`plan`]).
    failed_for: Option<Key>,
    /// The texture sizes the slots were made at: motion, depth (whole textures; the used part is [`used_size`]).
    sizes: [[u32; 2]; 2],
    /// Sets replaced by a remake, kept until no list can still name them.
    retired: Vec<RetiredSet>,
    /// The own-depth ring (STEADY's GLASS only; else empty), and the rings a remake replaced.
    own: Vec<OwnSlot>,
    retired_own: Vec<RetiredOwn>,
    /// The copies recorded since the start (one per title frame): the age of a retired own ring.
    frames: u64,
}

const SLOT_NONE: Slot =
    Slot { depth: None, motion: None, surfaces: Vec::new(), frame: None, ready: None, surfaces_copied: false };

static COPIES: Mutex<Copies> = Mutex::new(Copies {
    slots: [SLOT_NONE, SLOT_NONE, SLOT_NONE],
    depth: 2,
    made_for: None,
    pending: None,
    failed_for: None,
    sizes: [[0, 0]; 2],
    retired: Vec::new(),
    own: Vec::new(),
    retired_own: Vec::new(),
    frames: 0,
});

fn copies_lock() -> MutexGuard<'static, Copies> {
    COPIES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Our copies, once made.
#[allow(dead_code)] // (§1.7 interface; slides read `next_motion`.)
pub(crate) fn copies() -> Option<MutexGuard<'static, Copies>> {
    let c = copies_lock();
    c.made_for.is_some().then_some(c)
}

impl Copies {
    /// The own-depth ring retired with the copies: kept here until its copies have run ([`Copies::settle_own`]);
    /// slides' leases keep its textures besides, behind our lists' signals.
    fn retire_own(&mut self) {
        let old = std::mem::take(&mut self.own);
        if !old.is_empty() {
            self.retired_own.push(RetiredOwn { slots: old, at: self.frames });
        }
    }

    /// The N+1 set replaced, retired (nothing was copied into a never-made set).
    fn retire_set(&mut self) {
        let old = std::mem::take(&mut self.slots);
        if old.iter().any(|s| s.motion.is_some()) {
            self.retired.push(RetiredSet { slots: old, at: self.frames });
        }
    }

    /// The retired N+1 sets whose copies have all finished on the card (or were never signalled for
    /// [`UNSIGNALLED_FRAMES`]), taken out; the rest kept. Polled, never waited for.
    fn take_settled_sets(&mut self) -> Vec<[Slot; MOST_SLOTS]> {
        self.take_settled_with(&done_on_card)
    }

    /// [`Copies::take_settled_sets`] with `done` saying whether a group signal has been reached.
    fn take_settled_with(&mut self, done: &dyn Fn(Sent) -> bool) -> Vec<[Slot; MOST_SLOTS]> {
        if self.retired.is_empty() {
            return Vec::new();
        }
        let frames = self.frames;
        let (free, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.retired).into_iter().partition(|r| {
            let slots: Vec<_> = r.slots.iter().map(|s| (s.frame, s.ready)).collect();
            own_ring_free(&slots, r.at, frames, done)
        });
        self.retired = kept;
        free.into_iter().map(|r| r.slots).collect()
    }

    /// Retired own rings whose copies have all finished on the card (each slot's group signal, on its own queue's
    /// fence) are let go; one with a copy never signalled after [`UNSIGNALLED_FRAMES`] too.
    fn settle_own(&mut self) {
        if self.retired_own.is_empty() {
            return;
        }
        let frames = self.frames;
        self.retired_own.retain(|r| {
            let slots: Vec<_> = r.slots.iter().map(|o| (o.frame, o.ready)).collect();
            !own_ring_free(&slots, r.at, frames, &done_on_card)
        });
    }

    /// Remade for `key` (`descs`: motion, depth; `surfaces` with FILL): the old set retired. False if a texture
    /// could not be made (the slots are then empty).
    fn remake(&mut self, key: Key, descs: [&D3D12_RESOURCE_DESC; 2], surfaces: &[D3D12_RESOURCE_DESC]) -> bool {
        let ok = self.remake_slots(&key, descs, surfaces);
        if ok {
            self.failed_for = None;
            self.made_for = Some(key);
        } else {
            self.failed_for = Some(key);
        }
        ok
    }

    fn remake_slots(&mut self, key: &Key, descs: [&D3D12_RESOURCE_DESC; 2], surfaces: &[D3D12_RESOURCE_DESC]) -> bool {
        self.retire_set();
        self.retire_own();
        self.made_for = None;
        let like = |desc: &D3D12_RESOURCE_DESC| {
            let mut d = *desc;
            d.Alignment = 0;
            // Written by copies, read by the slides' shaders.
            d.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            d
        };
        // Every texture Mud-Vision makes is counted (memory.rs): what the device places for each.
        let make = |desc: &D3D12_RESOURCE_DESC| {
            let d = like(desc);
            let t = crate::dlssfg::texture(&d, REST)?;
            super::memory::made(placed_bytes(&d));
            Some(t)
        };
        self.depth = depth_wanted();
        for slot in self.slots.iter_mut().take(self.depth) {
            let (Some(motion), Some(depth)) = (make(descs[0]), make(descs[1])) else {
                self.slots = Default::default();
                return false;
            };
            let mut made = Vec::with_capacity(surfaces.len());
            for desc in surfaces {
                let Some(t) = make(desc) else {
                    self.slots = Default::default();
                    return false;
                };
                made.push(t);
            }
            *slot = Slot { depth: Some(depth), motion: Some(motion), surfaces: made, ..SLOT_NONE };
        }
        // (GLASS: N's own depth, made like N+1's depth copies; none made leaves the ring empty, the stash's test.)
        if glass_wanted() {
            let bytes = placed_bytes(&like(descs[1]));
            let own: Option<Vec<OwnSlot>> = (0..own_ring_len(self.depth))
                .map(|_| make(descs[1]).map(|t| OwnSlot { tex: Arc::new(OwnTex(t, bytes)), frame: None, ready: None, render: None }))
                .collect();
            self.own = own.unwrap_or_default();
        }
        self.sizes = [[descs[0].Width as u32, descs[0].Height], [descs[1].Width as u32, descs[1].Height]];
        tracing::info!(
            motion = format_args!("{}x{} format {}", key.motion.0, key.motion.1, key.motion.2),
            depth = format_args!("{}x{} format {}", key.depth.0, key.depth.1, key.depth.2),
            surfaces = surfaces.len(),
            "Mud-Vision: copies of the next frame's motion and depth made"
        );
        true
    }
}

/// The bytes the device places for a texture of `desc` (0 without a host: tests).
pub(super) fn placed_bytes(desc: &D3D12_RESOURCE_DESC) -> u64 {
    let Some(host) = crate::host::host() else { return 0 };
    // SAFETY: a plain query on a live device.
    unsafe { host.device.GetResourceAllocationInfo(0, &[*desc]).SizeInBytes }
}

/// Why a copy was not recorded (since the start; the report's lines, 1008 aux 1 and tests).
static SKIPPED: [AtomicU64; SKIPS] = [const { AtomicU64::new(0) }; SKIPS];
const SKIPS: usize = 7;
const SKIP_UNKNOWN: usize = 0;
const SKIP_UNPROVEN: usize = 1;
const SKIP_REMADE: usize = 2;
const SKIP_FAILED: usize = 3;
/// The slot already holds this frame's copy (a second phase-82 end in one frame): a slide may be reading it.
const SKIP_AGAIN: usize = 4;
/// The depth's used part is not the vectors' size ([`used_size`]): the slide could not address both.
const SKIP_SIZES: usize = 5;
/// Motion or depth changed once ([`Plan::Wait`]).
const SKIP_WAIT: usize = 6;
/// Copies made without the surfaces (they changed, or do not fit: [`surfaces_fit`]); counted, not a skip.
static SURFACES_DROPPED: AtomicU64 = AtomicU64::new(0);
/// The last window's [`SKIPPED`] and [`SURFACES_DROPPED`], for 1008 aux 1's differences.
static SAID: Mutex<[u64; SKIPS + 1]> = Mutex::new([0; SKIPS + 1]);

/// host.rs submit, graphics queue: our own list, recorded here and placed after list `gbuffer_end`
/// (phase::gbuffer_end). Copies motion and depth (and surfaces) of frame `id` into slot `id % 2`,
/// bracketing the title's resources with `crate::barriers::bracket(.., ACCESS_COPY_SOURCE)` and putting
/// them back. False: nothing to copy (targets unknown, sizes changed, a mismatch seen this frame) → no
/// slide uses N+1's motion for this frame (counted).
///
/// Call it once the lists up to `gbuffer_end` have had their layouts applied (`HostList::layouts_submitted`), and
/// before any later list's are: the brackets start from the layouts those lists leave.
pub(crate) fn record_copy(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, id: FrameId) -> bool {
    if !super::on() {
        return false;
    }
    let skip = |why: usize| {
        SKIPPED[why].fetch_add(1, Relaxed);
        false
    };
    // The title's textures (held here until the list is recorded; the copies' own Arcs keep them alive while
    // `Learned` names them, and a remake retires our textures rather than dropping them).
    let (motion, depth, surfaces, details) = {
        let l = learned();
        let Some(motion) = l.motion.clone() else { return skip(SKIP_UNKNOWN) };
        let Some(depth) = l.depth.clone().or_else(|| l.fsr_depth.clone()) else { return skip(SKIP_UNKNOWN) };
        if !l.verdicts.copy_ok(ptr(&motion)) {
            return skip(SKIP_UNPROVEN);
        }
        let surfaces = if super::fill::wanted() { l.surfaces.clone() } else { Vec::new() };
        (motion, depth, surfaces, l.details)
    };
    // SAFETY: live resources.
    let (motion_desc, depth_desc) = unsafe { (motion.texture.GetDesc(), depth.texture.GetDesc()) };
    let tex_size = |d: &D3D12_RESOURCE_DESC| [d.Width as u32, d.Height];
    if let Some(d) = details
        && used_size(&d, tex_size(&motion_desc), tex_size(&depth_desc)).is_none()
    {
        return skip(SKIP_SIZES);
    }
    let mut surface_descs: Vec<_> = surfaces.iter().map(|s| unsafe { s.texture.GetDesc() }).collect();
    let mut key = Key {
        motion: key_of(&motion_desc),
        depth: key_of(&depth_desc),
        surfaces: surface_descs.iter().map(key_of).collect(),
    };
    if !key.surfaces.is_empty() && !surfaces_fit(&key.depth, &key.surfaces) {
        SURFACES_DROPPED.fetch_add(1, Relaxed);
        key.surfaces.clear();
        surface_descs.clear();
    }
    let mut copies = copies_lock();
    copies.frames += 1;
    copies.settle_own();
    let with_surfaces = {
        let c = &mut *copies;
        match plan(c.made_for.as_ref(), &mut c.pending, c.failed_for.as_ref(), &key) {
            Plan::Copy { surfaces } => surfaces,
            Plan::Wait => return skip(SKIP_WAIT),
            Plan::Failed => return skip(SKIP_FAILED),
            // Changed on two frames in a row (or the first frames): made now, used from the next frame.
            Plan::Remake => {
                return if c.remake(key, [&motion_desc, &depth_desc], &surface_descs) {
                    skip(SKIP_REMADE)
                } else {
                    skip(SKIP_FAILED)
                };
            }
        }
    };
    if !with_surfaces && !key.surfaces.is_empty() {
        SURFACES_DROPPED.fetch_add(1, Relaxed);
    }
    let slots_used = copies.depth;
    let render = details.and_then(|d| used_size(&d, copies.sizes[0], copies.sizes[1]));
    let slot = &mut copies.slots[slot_of(id, slots_used)];
    // A second phase-82 end of the same frame: the first copy is kept (slides of N may be reading this slot on the
    // present queue already; writing it again on the graphics queue would race them).
    if !may_write(slot.frame, id) {
        return skip(SKIP_AGAIN);
    }
    let (Some(our_motion), Some(our_depth)) = (slot.motion.clone(), slot.depth.clone()) else {
        return skip(SKIP_FAILED);
    };
    slot.frame = Some(id);
    slot.ready = None;
    slot.surfaces_copied = with_surfaces && slot.surfaces.len() == surfaces.len();
    let taken = if slot.surfaces_copied { slot.surfaces.len() } else { 0 };
    let ours: Vec<ID3D12Resource> =
        [our_motion.clone(), our_depth.clone()].into_iter().chain(slot.surfaces.iter().take(taken).cloned()).collect();
    let surfaces: Vec<_> = surfaces.into_iter().take(taken).collect();
    // (GLASS: N's own depth into an own slot no slide holds; never one a gated slide may still read.)
    let own_tex = if copies.own.is_empty() {
        None
    } else {
        let held: Vec<_> = copies.own.iter().map(|o| (o.frame, o.leased())).collect();
        // (Frames within own_slots of id may still have slides recorded; the ring's spare slots are for leases.)
        match own_pick(&held, id, own_slots(slots_used) as u64) {
            Some(i) => {
                let o = &mut copies.own[i];
                o.frame = Some(id);
                o.ready = None;
                o.render = render;
                Some(o.tex.0.clone())
            }
            None => {
                OWN[OWN_ALL_HELD].fetch_add(1, Relaxed);
                None
            }
        }
    };
    let ours: Vec<ID3D12Resource> = ours.into_iter().chain(own_tex.iter().cloned()).collect();
    drop(copies);
    // The title's textures from the layouts the submitted lists left them in to a copy's read, and back.
    let mut there = Vec::new();
    let mut back = Vec::new();
    for t in std::iter::once(&motion).chain(std::iter::once(&depth)).chain(surfaces.iter()) {
        let (to, from) = crate::barriers::bracket(t, crate::barriers::ACCESS_COPY_SOURCE);
        there.extend(to);
        back.extend(from);
    }
    let into: Vec<_> = ours.iter().map(|t| crate::host::transition(t, REST, D3D12_RESOURCE_STATE_COPY_DEST)).collect();
    let out: Vec<_> = ours.iter().map(|t| crate::host::transition(t, D3D12_RESOURCE_STATE_COPY_DEST, REST)).collect();
    // SAFETY: an open list of ours; the title's textures in a copy-source layout between the brackets, ours in
    // COPY_DEST between their transitions; each pair made alike (same size and format).
    unsafe {
        list.ResourceBarrier(&into);
        crate::barriers::record_textures(list, &there);
        list.CopyResource(&our_motion, &motion.texture);
        list.CopyResource(&our_depth, &depth.texture);
        for (ours, theirs) in ours[2..].iter().zip(surfaces.iter()) {
            list.CopyResource(ours, &theirs.texture);
        }
        if let Some(own) = &own_tex {
            list.CopyResource(own, &depth.texture);
        }
        crate::barriers::record_textures(list, &back);
        list.ResourceBarrier(&out);
    }
    // (STEADY's NEXT: N+1's stash, behind the copies on this list; our copies are back in REST, which it reads them in.
    // The copies' lock is let go: the slides take the stash's lock first, then this one.)
    if next_stash_wanted() {
        stash_next(list, id, &our_motion, &our_depth, render, details);
    }
    let _ = host;
    {
        let mut ring = super::frame::ring();
        if let Some(f) = ring.get_mut(id) {
            f.slot = slot_of(id, slots_used) as u8;
        }
    }
    learned().verdicts.cut_at_phase += 1;
    true
}

/// The list's group signal arrived (HostList::after_group_signal): mv_ready(id) = sent.
pub(crate) fn copied(id: FrameId, sent: Sent) {
    {
        let mut copies = copies_lock();
        if let Some(o) = copies.own.iter_mut().find(|o| o.frame == Some(id)) {
            o.ready = Some(sent);
        }
        let depth = copies.depth;
        let slot = &mut copies.slots[slot_of(id, depth)];
        if slot.frame != Some(id) {
            return;
        }
        slot.ready = Some(sent);
    }
    if let Some(f) = super::frame::ring().get_mut(id) {
        f.mv_ready = Some(sent);
    }
}

/// What slides read for frame `id` (the slot's textures, their size, inverted depth, the motion scale).
pub(crate) struct NextMotion {
    pub depth: ID3D12Resource,
    pub motion: ID3D12Resource,
    pub render: [u32; 2],
    pub scale: [f32; 2],
    pub inverted: bool,
    pub ready: Sent,
}

/// Frame `id`'s copies once its group signalled (`ready` is a value whose Signal has returned), with the dispatch's
/// details; None before, for a slot written over by a later frame, or before any dispatch's details.
/// `scale` turns a motion texel into a UV offset; the textures are in the title's formats (a depth format for
/// depth: views use its R32/R24 read format).
pub(crate) fn next_motion(id: FrameId) -> Option<NextMotion> {
    let details = learned().details?;
    let copies = copies_lock();
    let slot = &copies.slots[slot_of(id, copies.depth)];
    if slot.frame != Some(id) {
        return None;
    }
    let render = used_size(&details, copies.sizes[0], copies.sizes[1])?;
    Some(NextMotion {
        depth: slot.depth.clone()?,
        motion: slot.motion.clone()?,
        render,
        scale: details.scale,
        inverted: details.inverted,
        ready: slot.ready?,
    })
}

/// Whether STEADY's GLASS, HALO or GAPS asks for N's own depth (the master on, an AMD card, a bit set).
fn glass_wanted() -> bool {
    super::steady::flags() & super::steady::flag::OWN_DEPTH != 0
}

/// The own slot frame `id`'s copy goes into (pure; `slots`: each one's frame and whether a slide holds it): never one a
/// slide still holds, however long its gate is held (the card grid's hold, its 500 ms watchdog: the lease is let go only
/// behind the slide list's own signal), nor one whose frame's slides may still be recorded (a frame f within `late`
/// frames of `id`: [`own_slots`], the lease only comes when a slide is recorded); an empty one first, else the oldest
/// frame. None: no slot free, no copy (that frame's slides take the stash's test).
fn own_pick(slots: &[(Option<FrameId>, bool)], id: FrameId, late: u64) -> Option<usize> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, (frame, leased))| !leased && frame.is_none_or(|f| f.0.saturating_add(late) <= id.0))
        .min_by_key(|(_, (frame, _))| frame.map_or(0, |f| f.0.saturating_add(1)))
        .map(|(i, _)| i)
}

/// A group signal reached on its own queue's fence (no host: never).
fn done_on_card(s: Sent) -> bool {
    // SAFETY: a host queue's live fence.
    crate::host::host().is_some_and(|h| unsafe { h.queue_fence(s.queue).GetCompletedValue() } >= s.value)
}

/// A retired own ring may be let go (pure; `slots`: each one's frame and group signal): every copy recorded into it has
/// finished on the card (`done`), or a copy never signalled was recorded `UNSIGNALLED_FRAMES` or more frames ago
/// (`at`: when it was retired, `now`: the frames since the start).
fn own_ring_free(slots: &[(Option<FrameId>, Option<Sent>)], at: u64, now: u64, done: &dyn Fn(Sent) -> bool) -> bool {
    slots.iter().all(|&(frame, ready)| match (frame, ready) {
        (None, _) => true,
        (Some(_), Some(s)) => done(s),
        (Some(_), None) => now.saturating_sub(at) >= UNSIGNALLED_FRAMES,
    })
}

/// N's own phase-82 depth for N's slides (STEADY's GLASS): the copy made like N+1's, before the glass and the water, in
/// its own slot, held by this value (the lease) until [`hold_for_list`] hands it to the list's retirement.
pub(crate) struct OwnDepth {
    lease: Arc<OwnTex>,
    /// The size its copy was addressed at.
    pub render: [u32; 2],
    pub ready: Sent,
}

impl OwnDepth {
    pub(crate) fn depth(&self) -> &ID3D12Resource {
        &self.lease.0
    }
}

/// Why N's own depth was not read (the stash's covered test then, as before): [`OWN`]'s fields after `USED`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnRefused {
    /// No own slot holds the frame (never copied, or written over once no slide held it).
    NotHeld = 1,
    /// Its copy has not finished on the card (never waited for).
    NotDone = 2,
    /// Addressed at another size than N+1's, or before any dispatch's details.
    Size = 3,
}

/// Frame `n`'s own phase-82 depth, while an own slot holds it and its group has signalled; the lease taken here keeps
/// the slot from being written again ([`own_pick`]). The caller checks it finished on the card and its size (`NotDone`,
/// `Size`), and hands a bound one to [`hold_for_list`].
pub(crate) fn own_depth(n: FrameId) -> Result<OwnDepth, OwnRefused> {
    let copies = copies_lock();
    let Some(o) = copies.own.iter().find(|o| o.frame == Some(n)) else { return Err(OwnRefused::NotHeld) };
    let Some(ready) = o.ready else { return Err(OwnRefused::NotDone) };
    let Some(render) = o.render else { return Err(OwnRefused::Size) };
    Ok(OwnDepth { lease: o.tex.clone(), render, ready })
}

thread_local! {
    /// The leases of the slides recorded into the list now being recorded on this thread (`dlssfg`'s `run`).
    static LEASES: std::cell::RefCell<Vec<Box<dyn std::any::Any + Send>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A slide bound `d` in the list being recorded: its slot is held until that list has run ([`take_leases`]).
pub(crate) fn hold_for_list(d: OwnDepth) {
    hold_until_run(Box::new(d.lease));
}

/// Anything a slide recorded into the list being recorded needs kept until that list has run: dropped behind the
/// list's own signal, kept by the present queue where it ran unsignalled, or dropped where it never ran
/// ([`take_leases`]). The cut pass's read-back slots know their list has run so (`slide::Cuts`).
pub(crate) fn hold_until_run(thing: Box<dyn std::any::Any + Send>) {
    LEASES.with(|l| l.borrow_mut().push(thing));
}

/// `dlssfg`'s `run`, after recording a list of ours: the leases its slides took, for `Presenting::retire` behind the
/// list's own signal (on its own queue's fence: no wait, no fence shared across queues), the present queue's keeping
/// where it ran unsignalled, or let go where it never ran. None when none (always with the master off, or with GLASS
/// and CUTS off).
pub(crate) fn take_leases() -> Option<Box<dyn std::any::Any + Send>> {
    let v = LEASES.with(|l| std::mem::take(&mut *l.borrow_mut()));
    (!v.is_empty()).then(|| Box::new(v) as Box<dyn std::any::Any + Send>)
}

/// N's own depth since the start: [used, not held, not done, size, a copy skipped with every own slot held].
static OWN: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const USED: usize = 0;
const OWN_ALL_HELD: usize = 4;
/// The last window's [`OWN`], for 1008 aux 2's differences.
static OWN_SAID: Mutex<[u64; 5]> = Mutex::new([0; 5]);

/// One mode-0 slide with GLASS asked: N's own depth read (Ok) or why not.
pub(crate) fn own_counted(r: Result<(), OwnRefused>) {
    let at = match r {
        Ok(()) => USED,
        Err(why) => why as usize,
    };
    OWN[at].fetch_add(1, Relaxed);
}

/// 1008 aux 2's fields from the counts since the start and the last window's: used, not held, not done, size + copies
/// skipped with every own slot held. Pure.
fn own_fields(now: &[u64; 5], said: &[u64; 5]) -> [u64; 4] {
    let d = |i: usize| now[i].saturating_sub(said[i]);
    [d(USED), d(OwnRefused::NotHeld as usize), d(OwnRefused::NotDone as usize), d(OwnRefused::Size as usize) + d(OWN_ALL_HELD)]
}

/// M3 fill (`fill::surfaces_for`): frame `id`'s copied G-buffer surfaces (albedo, normal) once ready. `id` is the
/// frame whose G-buffer they are (N+1 for the slides after N), as for [`next_motion`]; the same list copied them, so
/// [`NextMotion::ready`] covers them.
pub(crate) fn surfaces(id: FrameId) -> Option<[ID3D12Resource; 2]> {
    let copies = copies_lock();
    let slot = &copies.slots[slot_of(id, copies.depth)];
    if slot.frame != Some(id) || slot.ready.is_none() || !slot.surfaces_copied {
        return None;
    }
    match slot.surfaces.as_slice() {
        [a, b, ..] => Some([a.clone(), b.clone()]),
        _ => None,
    }
}

/// Resize, chain remake, generator change: what was learned and copied is forgotten (textures retired).
pub(crate) fn reset() {
    {
        let mut l = learned();
        let window_from = l.window_from;
        *l = Learned { window_from, ..LEARNED_NONE };
    }
    let mut c = copies_lock();
    c.retire_set();
    c.retire_own();
    c.made_for = None;
    c.pending = None;
    c.failed_for = None;
}

/// The copy sets [`reset`] and remakes retired, taken out to be let go once no list of ours can still name them
/// (the caller holds them behind its fence: `dlssfg`'s `mv_reset` / `mv_follow` through `Presenting::retire`).
/// None when nothing is retired. Without it the retired sets were only dropped by a later reset while on.
/// Copies into them ran in the title's lists, which our fence does not cover: only the sets whose copies have finished
/// on the card are handed out ([`Copies::take_settled_sets`]); the rest wait for a later call (`mv_follow` asks at
/// every title present while on). Retired own rings are never handed out: they are let go here once their copies have
/// finished (`Copies::settle_own`), slides' leases keeping their textures behind our lists.
pub(crate) fn forget_retired() -> Option<Box<dyn std::any::Any + Send>> {
    let mut c = copies_lock();
    c.settle_own();
    let free = c.take_settled_sets();
    if free.is_empty() {
        return None;
    }
    Some(Box::new(free))
}

/// Whether frame `id`'s copy may be written into a slot holding `held`: not when it already holds `id` (a slide
/// may be reading it).
fn may_write(held: Option<FrameId>, id: FrameId) -> bool {
    held != Some(id)
}

/// Copies not recorded since the start: [targets unknown, unproven or mismatched, remade, failed, again (slot
/// already holds the frame), sizes (depth and vectors differ), wait (a change seen once)].
pub(crate) fn skipped() -> [u64; SKIPS] {
    std::array::from_fn(|i| SKIPPED[i].load(Relaxed))
}

/// 1008 aux 1's fields from the counts since the start (`now`: [`SKIPPED`] then [`SURFACES_DROPPED`]) and the last
/// window's: again, sizes, surfaces dropped, remade + failed + wait. Pure.
fn skip_fields(now: &[u64; SKIPS + 1], said: &[u64; SKIPS + 1]) -> [u64; 4] {
    let d = |i: usize| now[i].saturating_sub(said[i]);
    [d(SKIP_AGAIN), d(SKIP_SIZES), d(SKIPS), d(SKIP_REMADE) + d(SKIP_FAILED) + d(SKIP_WAIT)]
}

/// Every 1008 window (beside aux 0's counts): aux 1, the copies refused for the review-1 guards, as differences.
fn say_skips() {
    let mut now = [0u64; SKIPS + 1];
    now[..SKIPS].copy_from_slice(&skipped());
    now[SKIPS] = SURFACES_DROPPED.load(Relaxed);
    let p = {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let p = skip_fields(&now, &said);
        *said = now;
        p
    };
    super::events::emit_note(super::events::TARGET, 1, p, "skips: again, sizes, surfaces_dropped, remake_wait");
    // (aux 2, only with STEADY's GLASS, HALO or GAPS: how often N's slides read N's own depth.)
    if super::steady::flags() & super::steady::flag::OWN_DEPTH != 0 {
        let now: [u64; 5] = std::array::from_fn(|i| OWN[i].load(Relaxed));
        let p = {
            let mut said = OWN_SAID.lock().unwrap_or_else(|e| e.into_inner());
            let p = own_fields(&now, &said);
            *said = now;
            p
        };
        super::events::emit_note(super::events::TARGET, 2, p, "own depth: used, not_held, not_done, size_or_all_held");
    }
    // (aux 3, only with STEADY's NEXT: N+1's stashes made, and how often the slides bound one.)
    if next_stash_wanted() {
        let now: [u64; 4] = std::array::from_fn(|i| NEXT[i].load(Relaxed));
        let p = {
            let mut said = NEXT_SAID.lock().unwrap_or_else(|e| e.into_inner());
            let p: [u64; 4] = std::array::from_fn(|i| now[i].saturating_sub(said[i]));
            *said = now;
            p
        };
        super::events::emit_note(super::events::TARGET, 3, p, "next stash: stashed, not_stashed, bound, dropped");
    }
}

/// STEADY's NEXT asks for N+1's stash (the master on, an AMD card, the bit set).
fn next_stash_wanted() -> bool {
    super::steady::flags() & super::steady::flag::NEXT != 0
}

/// The stash number of frame `id`'s early motion and depth (STEADY's NEXT): `crate::dlssfg::MV_NEXT_BASE` + its id,
/// apart from N's stashes and GDFG's own (`crate::gdfg::stash` keeps them in a ring of four of their own). Pure.
pub(crate) fn next_stash_game(id: FrameId) -> u64 {
    crate::dlssfg::MV_NEXT_BASE + id.0
}

/// N+1's stashes since the start: [stashed, not stashed (the pass refused, no size known, or the interpolator not
/// ready: warming, unbuilt or held), slides that bound one,
/// slides that asked and dropped NEXT (none held, another size or depth form, t15 taken by the shadow mask)].
static NEXT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The last window's [`NEXT`], for 1008 aux 3's differences.
static NEXT_SAID: Mutex<[u64; 4]> = Mutex::new([0; 4]);

/// One mode-0 slide with NEXT asked: N+1's stash bound (true) or the bit dropped.
pub(crate) fn next_counted(bound: bool) {
    NEXT[if bound { 2 } else { 3 }].fetch_add(1, Relaxed);
}

/// STEADY's NEXT: frame `id`'s copies (ours, in [`REST`], just copied on `list`) stashed by GDFG's own stash pass under
/// [`next_stash_game`], in the same list (so done on the card with the copy, `copied`'s signal; the slides read it only
/// once `next_motion` gives that copy). The size is what the slides address the copies at ([`used_size`] at the copy:
/// `render`), the grid the same (mode 0 reads motion at depth's texels), the scale [`Details::scale`] times it (GDFG's
/// stash divides by the grid). No masks or classes beyond the depth's stencil, no camera. Never waits on the title's
/// thread: `crate::gdfg::stash_if_ready` (still warming, not built, or held by the pacer: counted not stashed).
fn stash_next(list: &ID3D12GraphicsCommandList, id: FrameId, motion: &ID3D12Resource, depth: &ID3D12Resource, render: Option<[u32; 2]>, details: Option<Details>) {
    let (Some(r), Some(d)) = (render, details) else {
        NEXT[1].fetch_add(1, Relaxed);
        return;
    };
    let stashed = crate::gdfg::stash_if_ready(&crate::gdfg::GameMotion {
        list,
        frame: next_stash_game(id),
        motion: (motion, REST),
        depth: (depth, REST),
        render: r,
        grid: r,
        scale: [d.scale[0] * r[0] as f32, d.scale[1] * r[1] as f32],
        inverted: d.inverted,
        reactive: None,
        transparency: None,
        camera: None,
    });
    NEXT[usize::from(!stashed)].fetch_add(1, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_alternates() {
        assert_eq!(slot_of(FrameId(0), 2), 0);
        assert_eq!(slot_of(FrameId(1), 2), 1);
        assert_eq!(slot_of(FrameId(2), 2), 0);
        assert_eq!(slot_of(FrameId(u64::MAX), 2), 1);
        // Frames N and N+1 never share a slot; with the ring's 3, nor N and N+2.
        for n in 0..100u64 {
            assert_ne!(slot_of(FrameId(n), 2), slot_of(FrameId(n + 1), 2));
            assert_ne!(slot_of(FrameId(n), 3), slot_of(FrameId(n + 1), 3));
            assert_ne!(slot_of(FrameId(n), 3), slot_of(FrameId(n + 2), 3));
        }
    }

    #[test]
    fn nothing_proven_before_a_dispatch() {
        let v = Verdicts::default();
        assert!(!v.copy_ok(1));
    }

    #[test]
    fn match_proves_and_counts() {
        let mut v = Verdicts::default();
        v.dispatch(Some(10), Some(20), 10, 20);
        assert!(v.copy_ok(10));
        assert!(!v.copy_ok(11));
        assert_eq!(v.take(), [1, 1, 0, 1]);
        assert_eq!(v.take(), [0, 0, 0, 0], "the window resets");
        assert!(v.copy_ok(10), "proof outlives the window");
    }

    #[test]
    fn no_velocity_depth_adopts_the_dispatch_depth() {
        let mut v = Verdicts::default();
        v.dispatch(Some(10), None, 10, 99);
        assert!(v.copy_ok(10));
        assert_eq!(v.take(), [1, 1, 0, 1]);
    }

    #[test]
    fn motion_mismatch_forgets_every_proof() {
        let mut v = Verdicts::default();
        v.dispatch(Some(10), Some(20), 10, 20);
        v.dispatch(Some(11), Some(20), 12, 20);
        assert!(!v.copy_ok(10));
        assert!(!v.copy_ok(11));
        assert_eq!(v.take(), [1, 2, 0, 2]);
    }

    #[test]
    fn depth_mismatch_refuses_the_copy() {
        let mut v = Verdicts::default();
        v.dispatch(Some(10), Some(20), 10, 21);
        assert!(!v.copy_ok(10));
        assert_eq!(v.take(), [1, 0, 0, 1]);
    }

    #[test]
    fn unknown_motion_is_a_mismatch() {
        let mut v = Verdicts::default();
        v.dispatch(None, None, 10, 20);
        assert!(!v.copy_ok(10));
        assert_eq!(v.take(), [0, 1, 0, 1]);
    }

    #[test]
    fn ping_pong_targets_both_proven_and_capped() {
        let mut v = Verdicts::default();
        v.dispatch(Some(10), None, 10, 1);
        v.dispatch(Some(11), None, 11, 1);
        assert!(v.copy_ok(10) && v.copy_ok(11));
        for m in 12..12 + PROVEN {
            v.dispatch(Some(m), None, m, 1);
        }
        assert_eq!(v.proven.len(), PROVEN);
        assert!(!v.copy_ok(10), "oldest proof dropped");
        // Proving one already proven adds nothing.
        v.dispatch(Some(12 + PROVEN - 1), None, 12 + PROVEN - 1, 1);
        assert_eq!(v.proven.len(), PROVEN);
    }

    #[test]
    fn cut_at_phase_is_counted_in_the_window() {
        let mut v = Verdicts::default();
        v.cut_at_phase += 3;
        assert_eq!(v.take(), [0, 0, 3, 0]);
    }

    #[test]
    fn details_scale_over_size() {
        let d = details_of([2.0, -4.0], [1000, 500], [1000, 500], true);
        assert_eq!(d.scale, [0.002, -0.008]);
        assert!(d.inverted);
        // A scale of 0 is 1; a size of 0 is 1.
        let d = details_of([0.0, 0.0], [0, 4], [0, 4], false);
        assert_eq!(d.scale, [1.0, 0.25]);
        assert!(!d.inverted);
    }

    #[test]
    fn render_size_is_the_vectors_size_not_the_texture() {
        // Dynamic resolution: the title draws 1707x960 into 2560x1440 textures.
        let d = details_of([1.0, 1.0], [1707, 960], [1707, 960], false);
        assert_eq!(used_size(&d, [2560, 1440], [2560, 1440]), Some([1707, 960]));
        // Never past the texture.
        let d = details_of([1.0, 1.0], [4000, 960], [4000, 960], false);
        assert_eq!(used_size(&d, [2560, 1440], [2560, 1440]), Some([2560, 960]));
        // Same size everywhere: the texture's.
        let d = details_of([1.0, 1.0], [2560, 1440], [2560, 1440], false);
        assert_eq!(used_size(&d, [2560, 1440], [2560, 1440]), Some([2560, 1440]));
    }

    #[test]
    fn vectors_at_output_with_render_depth_are_refused() {
        // Motion at the output (2560x1440), depth at the render size (1707x960): one render_size cannot address
        // both, so the slide gets no N+1 motion (it falls back to slide 1's path).
        let d = details_of([1.0, 1.0], [2560, 1440], [1707, 960], false);
        assert_eq!(used_size(&d, [2560, 1440], [1707, 960]), None);
        // A zero size is refused too.
        let d = details_of([1.0, 1.0], [0, 0], [0, 0], false);
        assert_eq!(used_size(&d, [8, 8], [8, 8]), None);
    }

    fn tex(w: u64, h: u32, format: i32) -> TexKey {
        (w, h, format, 1, 1, 1)
    }

    fn key(surfaces: Vec<TexKey>) -> Key {
        Key { motion: tex(100, 50, 34), depth: tex(100, 50, 40), surfaces }
    }

    #[test]
    fn surfaces_must_be_two_at_the_depth_size_single_sampled() {
        let depth = tex(100, 50, 40);
        assert!(surfaces_fit(&depth, &[tex(100, 50, 28), tex(100, 50, 24)]), "formats may differ from depth");
        assert!(!surfaces_fit(&depth, &[tex(100, 50, 28)]), "one surface");
        assert!(!surfaces_fit(&depth, &[tex(200, 50, 28), tex(100, 50, 24)]), "another width");
        assert!(!surfaces_fit(&depth, &[tex(100, 50, 28), tex(100, 25, 24)]), "another height");
        let mut msaa = tex(100, 50, 28);
        msaa.5 = 4;
        assert!(!surfaces_fit(&depth, &[msaa, tex(100, 50, 24)]), "multisampled");
    }

    #[test]
    fn key_covers_surface_format_and_samples() {
        // A surface changing format (or sample count) at the same size and count is another key.
        assert_ne!(key(vec![tex(100, 50, 28), tex(100, 50, 24)]), key(vec![tex(100, 50, 10), tex(100, 50, 24)]));
        let mut a = tex(100, 50, 28);
        a.5 = 2;
        assert_ne!(key(vec![tex(100, 50, 28), tex(100, 50, 24)]), key(vec![a, tex(100, 50, 24)]));
    }

    #[test]
    fn first_frames_wait_then_remake_then_copy() {
        let k = key(vec![tex(100, 50, 28), tex(100, 50, 24)]);
        let mut pending = None;
        assert_eq!(plan(None, &mut pending, None, &k), Plan::Wait);
        assert_eq!(plan(None, &mut pending, None, &k), Plan::Remake);
        assert_eq!(plan(Some(&k), &mut pending, None, &k), Plan::Copy { surfaces: true });
        assert!(pending.is_none());
        let bare = key(Vec::new());
        assert_eq!(plan(Some(&bare), &mut pending, None, &bare), Plan::Copy { surfaces: false });
    }

    #[test]
    fn surfaces_changing_size_or_format_remake_after_two_frames() {
        let a = key(vec![tex(100, 50, 28), tex(100, 50, 24)]);
        let b = key(vec![tex(100, 50, 10), tex(100, 50, 24)]);
        let mut pending = None;
        // Motion and depth are still copied, without the surfaces, while the change is new.
        assert_eq!(plan(Some(&a), &mut pending, None, &b), Plan::Copy { surfaces: false });
        assert_eq!(plan(Some(&a), &mut pending, None, &b), Plan::Remake);
    }

    #[test]
    fn alternating_mrt_sets_never_remake() {
        let a = key(vec![tex(100, 50, 28), tex(100, 50, 24)]);
        let b = key(vec![tex(100, 50, 10), tex(100, 50, 10)]);
        let mut pending = None;
        for _ in 0..10 {
            assert_eq!(plan(Some(&a), &mut pending, None, &b), Plan::Copy { surfaces: false });
            assert_eq!(plan(Some(&a), &mut pending, None, &a), Plan::Copy { surfaces: true });
        }
    }

    #[test]
    fn motion_change_waits_and_a_failed_remake_is_not_retried() {
        let a = key(Vec::new());
        let mut b = key(Vec::new());
        b.motion = tex(200, 100, 34);
        let mut pending = None;
        assert_eq!(plan(Some(&a), &mut pending, None, &b), Plan::Wait, "nothing copied into slots of another size");
        assert_eq!(plan(Some(&a), &mut pending, None, &b), Plan::Remake);
        // The remake failed (made_for None, failed_for b): not tried again while b holds.
        assert_eq!(plan(None, &mut pending, Some(&b), &b), Plan::Failed);
        assert_eq!(plan(None, &mut pending, Some(&b), &b), Plan::Failed);
        // Something changed: tried again after two frames.
        assert_eq!(plan(None, &mut pending, Some(&b), &a), Plan::Wait);
        assert_eq!(plan(None, &mut pending, Some(&b), &a), Plan::Remake);
    }

    #[test]
    fn a_second_copy_of_the_same_frame_is_refused() {
        assert!(may_write(None, FrameId(5)));
        assert!(may_write(Some(FrameId(3)), FrameId(5)), "the slot's older frame is replaced");
        assert!(!may_write(Some(FrameId(5)), FrameId(5)), "a slide may be reading frame 5's copy");
    }

    #[test]
    fn an_own_slot_a_slide_holds_is_never_written() {
        let f = |n: u64| Some(FrameId(n));
        // (Empty first, then the oldest frame; never the one already holding this frame.)
        // (Empty first, then the oldest frame old enough; never the one already holding this frame.)
        assert_eq!(own_pick(&[(f(3), false), (None, false), (f(8), false)], FrameId(9), 3), Some(1));
        assert_eq!(own_pick(&[(f(4), false), (f(2), false), (f(8), false)], FrameId(9), 3), Some(1));
        assert_eq!(own_pick(&[(f(9), false), (f(2), true)], FrameId(9), 3), None);
        // (The oldest is held by a slide still at its gate: the next oldest.)
        assert_eq!(own_pick(&[(f(4), false), (f(2), true), (f(8), false)], FrameId(9), 3), Some(0));
        // (Every slot held: no copy.)
        assert_eq!(own_pick(&[(f(4), true), (f(2), true), (f(3), true)], FrameId(9), 3), None);
    }

    #[test]
    fn a_gate_held_past_the_watchdog_keeps_its_slot() {
        // (A slide of frame 10 bound own slot 0 and waits at its gate: 500 ms at 60 fps is 30 frames. However many
        // frames come, slot 0 is not written while the lease is held: frames 11, 12, ... rotate through slots 1 and 2.)
        // (The picture ring's 3 N+1 slots: 4 own slots, a frame's slot free 4 frames on. With one held, some frames'
        // copies are skipped: their slides take the stash's test.)
        let late = own_slots(3) as u64;
        let mut slots = [(Some(FrameId(10)), true), (None, false), (None, false), (None, false)];
        let mut copied = 0;
        for id in 11..11 + 30u64 {
            if let Some(at) = own_pick(&slots, FrameId(id), late) {
                assert_ne!(at, 0, "frame {id} wrote the held slot");
                slots[at].0 = Some(FrameId(id));
                copied += 1;
            }
        }
        assert!(copied >= 20, "{copied} of 30 frames copied while the gate held");
        assert_eq!(slots[0].0, Some(FrameId(10)), "frame 10's depth still in its slot");
        // (Let go behind the list's signal: the slot is free again, the oldest.)
        slots[0].1 = false;
        assert_eq!(own_pick(&slots, FrameId(41), late), Some(0));
    }

    #[test]
    fn ns_slot_outlives_n3s_copy_before_ns_late_slide_takes_its_lease() {
        // (Picture ring: 3 N+1 slots, N's slides recorded until N+3's present. Frames 10, 11, 12 copied, no slide of 10
        // recorded yet (no lease): 13's copy, before 13's present, must not take 10's slot.)
        assert_eq!(own_slots(3), 4);
        let late = own_slots(3) as u64;
        let mut slots = [(None, false); 4];
        for (k, id) in (10..13u64).enumerate() {
            assert_eq!(own_pick(&slots, FrameId(id), late), Some(k));
            slots[k].0 = Some(FrameId(id));
        }
        let at = own_pick(&slots, FrameId(13), late).expect("the spare slot");
        assert_ne!(slots[at].0, Some(FrameId(10)), "13's copy wrote 10's depth before its last slide");
        slots[at].0 = Some(FrameId(13));
        // (After 13's present no slide of 10 is recorded: 14's copy takes 10's slot.)
        assert_eq!(slots[own_pick(&slots, FrameId(14), late).unwrap()].0, Some(FrameId(10)));
        // (Three slots would have had none to spare: 13's copy is skipped rather than write 10's.)
        let three = [(Some(FrameId(10)), false), (Some(FrameId(11)), false), (Some(FrameId(12)), false)];
        assert_eq!(own_pick(&three, FrameId(13), late), None);
        // (Without the ring: 2 N+1 slots, 3 own.)
        assert_eq!(own_slots(2), 3);
    }

    /// Quad 594 of the 12-30 flight (1008 aux 2: 4 copies skipped with every own slot held, 4 slides without N's own
    /// depth, in the window holding it): each frame's lease let go only when its slide list has run on the card, a few
    /// frames after its last slide is recorded (N + 3's present). With the ring at `own_slots` the one slot old enough
    /// was still leased and the copy skipped; with the spares every frame is copied, and never into a slot a lease
    /// holds or whose frame may still get a slide.
    #[test]
    fn a_lease_held_past_its_frames_skips_no_copy() {
        let late = own_slots(3) as u64;
        for (len, lag, want_all) in [(own_slots(3), 1u64, false), (own_ring_len(3), 1, true), (own_ring_len(3), 2, true)] {
            // (frame, the frame whose copy lets its lease go)
            let mut slots: Vec<(Option<FrameId>, u64)> = vec![(None, 0); len];
            let mut skipped = 0;
            for id in 10..200u64 {
                let held: Vec<_> = slots.iter().map(|&(f, free_at)| (f, f.is_some() && id < free_at)).collect();
                match own_pick(&held, FrameId(id), late) {
                    Some(at) => {
                        if let Some(f) = slots[at].0 {
                            assert!(f.0 + late <= id && id >= slots[at].1, "frame {id} wrote frame {}'s slot too soon", f.0);
                        }
                        // (Its last slide at id + 3's present; the list runs `lag` frames after.)
                        slots[at] = (Some(FrameId(id)), id + 3 + lag + 1);
                    }
                    None => skipped += 1,
                }
            }
            eprintln!("own ring {len} slots, lease lag {lag} frames: {skipped} of 190 copies skipped");
            if want_all {
                assert_eq!(skipped, 0, "ring {len}, lag {lag}");
            } else {
                assert!(skipped > 0, "the scene shows the skips ({skipped})");
            }
        }
        assert_eq!(own_ring_len(3), 6);
        assert_eq!(own_ring_len(2), 5);
    }

    #[test]
    fn a_retired_own_ring_goes_once_its_copies_ran() {
        let s = |v: u64| Some(Sent { queue: 0, value: v });
        let done = |sent: Sent| sent.value <= 5;
        // (Every copy signalled and reached: free; one not reached: kept.)
        assert!(own_ring_free(&[(Some(FrameId(1)), s(4)), (None, None)], 0, 1, &done));
        assert!(!own_ring_free(&[(Some(FrameId(1)), s(4)), (Some(FrameId(2)), s(6))], 0, 1, &done));
        // (A copy recorded and never signalled: kept, then let go after the frames bound.)
        assert!(!own_ring_free(&[(Some(FrameId(2)), None)], 10, 10 + UNSIGNALLED_FRAMES - 1, &done));
        assert!(own_ring_free(&[(Some(FrameId(2)), None)], 10, 10 + UNSIGNALLED_FRAMES, &done));
    }

    #[test]
    fn a_retired_n1_set_waits_for_its_copies_then_goes_behind_our_lists() {
        // (Off: nothing retired, nothing handed out.)
        assert!(forget_retired().is_none());
        let mut c = Copies {
            slots: Default::default(),
            depth: 2,
            made_for: None,
            pending: None,
            failed_for: None,
            sizes: [[0, 0]; 2],
            retired: Vec::new(),
            own: Vec::new(),
            retired_own: Vec::new(),
            frames: 10,
        };
        // (A set never made is not retired.)
        c.retire_set();
        assert!(c.retired.is_empty());
        // (Sets with a copy never signalled: kept until the frames bound, however many are retired: no set is dropped
        // at once past a count.)
        let never = |_: Sent| false;
        for k in 0..6 {
            c.retired.push(RetiredSet { slots: [Slot { frame: Some(FrameId(k)), ..SLOT_NONE }, SLOT_NONE, SLOT_NONE], at: 10 });
        }
        assert!(c.take_settled_with(&never).is_empty());
        assert_eq!(c.retired.len(), 6);
        c.frames = 10 + UNSIGNALLED_FRAMES - 1;
        assert!(c.take_settled_with(&never).is_empty());
        c.frames = 10 + UNSIGNALLED_FRAMES;
        assert_eq!(c.take_settled_with(&never).len(), 6);
        assert!(c.retired.is_empty());
        // (A set whose copy was signalled waits for the card, not the frames; once reached it goes.)
        c.retired.push(RetiredSet {
            slots: [Slot { frame: Some(FrameId(30)), ready: Some(Sent { queue: 0, value: 7 }), ..SLOT_NONE }, SLOT_NONE, SLOT_NONE],
            at: c.frames,
        });
        c.frames += 100;
        assert!(c.take_settled_with(&|s: Sent| s.value < 7).is_empty(), "signalled copies wait for the fence, not the frames");
        assert_eq!(c.take_settled_with(&|s: Sent| s.value <= 7).len(), 1);
        // (Empty slots, nothing copied: free at once.)
        c.retired = vec![RetiredSet { slots: Default::default(), at: c.frames }];
        assert_eq!(c.take_settled_with(&never).len(), 1);
    }

    #[test]
    fn a_lease_is_a_second_holder() {
        // (`OwnSlot::leased`: the ring's own Arc plus any slide's clone, until the list's retirement drops it.)
        let tex = Arc::new(());
        assert_eq!(Arc::strong_count(&tex), 1);
        let lease = tex.clone();
        assert!(Arc::strong_count(&tex) > 1);
        drop(lease);
        assert_eq!(Arc::strong_count(&tex), 1);
        // (Staged leases: none taken with nothing bound.)
        assert!(take_leases().is_none());
    }

    #[test]
    fn own_fields_are_window_differences() {
        let now = [5, 1, 2, 3, 4];
        assert_eq!(own_fields(&now, &[0; 5]), [5, 1, 2, 7]);
        assert_eq!(own_fields(&now, &now), [0; 4]);
        assert!(own_depth(FrameId(3)).is_err(), "nothing held with the master off");
    }

    #[test]
    fn skip_fields_are_window_differences() {
        let mut now = [0u64; SKIPS + 1];
        now[SKIP_AGAIN] = 3;
        now[SKIP_SIZES] = 7;
        now[SKIPS] = 2;
        now[SKIP_REMADE] = 1;
        now[SKIP_WAIT] = 1;
        now[SKIP_FAILED] = 4;
        assert_eq!(skip_fields(&now, &[0; SKIPS + 1]), [3, 7, 2, 6]);
        assert_eq!(skip_fields(&now, &now), [0, 0, 0, 0]);
        let mut later = now;
        later[SKIP_AGAIN] += 1;
        assert_eq!(skip_fields(&later, &now), [1, 0, 0, 0]);
    }

    #[test]
    fn off_entry_points_do_nothing() {
        // The master is off in tests (no AMD card read): nothing is learned, copied or handed out.
        assert!(!crate::gdfg::mudvision::on());
        velocity_pass(std::ptr::null(), None, &[]);
        copied(FrameId(3), Sent { queue: 0, value: 1 });
        assert!(next_motion(FrameId(3)).is_none());
        assert!(surfaces(FrameId(3)).is_none());
        assert!(copies().is_none());
        assert!(targets().motion.is_none());
    }
}
