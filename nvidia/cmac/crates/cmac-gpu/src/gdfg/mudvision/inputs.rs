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
/// Texture sets kept after a remake, until no list can still name them.
const RETIRED: usize = 4;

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
}

fn details_of(vectors_scale: [f32; 2], vectors_size: [u32; 2], inverted: bool) -> Details {
    let one = |v: f32| if v == 0.0 { 1.0 } else { v };
    Details {
        scale: [
            one(vectors_scale[0]) / vectors_size[0].max(1) as f32,
            one(vectors_scale[1]) / vectors_size[1].max(1) as f32,
        ],
        inverted,
    }
}

/// The ring slot of frame `id`.
fn slot_of(id: FrameId) -> usize {
    (id.0 % 2) as usize
}

/// What the copy is made for: the title textures' descriptions that matter to a copy of the whole resource.
type Key = [(u64, u32, i32, u16, u16); 2];

fn key_of(desc: &D3D12_RESOURCE_DESC) -> (u64, u32, i32, u16, u16) {
    (desc.Width, desc.Height, desc.Format.0, desc.DepthOrArraySize, desc.MipLevels)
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
    }
}

/// Beside [`at_dispatch`] in `dlssfg::dispatched` (L10 interface note: an addition, not in §1.7): the motion scale,
/// depth inversion and the upscaler's depth texture (used when the velocity pass binds no depth view).
pub(crate) fn dispatch_details(d: &crate::dlssfg::Dispatched) {
    if !super::on() {
        return;
    }
    let size = if d.vectors_at_output { d.upscale } else { d.render };
    let details = details_of(d.vectors_scale, size, d.depth_inverted);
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
}

/// Our textures (ring of 2 slots × {depth, motion} made like the title's (same size and format, so a whole-resource
/// copy holds), at render size; + surfaces with FILL), resting in a shader-readable state.
pub(crate) struct Copies {
    slots: [Slot; 2],
    made_for: Option<Key>,
    /// The size the slots were made at.
    render: [u32; 2],
    /// Sets replaced by a remake, kept until no list can still name them.
    retired: Vec<[Slot; 2]>,
}

static COPIES: Mutex<Copies> = Mutex::new(Copies {
    slots: [Slot { depth: None, motion: None, surfaces: Vec::new(), frame: None, ready: None }, Slot {
        depth: None,
        motion: None,
        surfaces: Vec::new(),
        frame: None,
        ready: None,
    }],
    made_for: None,
    render: [0, 0],
    retired: Vec::new(),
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
    /// Remade for `key` (`descs`: motion, depth; `surfaces` with FILL): the old set retired. False if a texture
    /// could not be made (the slots are then empty).
    fn remake(&mut self, key: Key, descs: [&D3D12_RESOURCE_DESC; 2], surfaces: &[D3D12_RESOURCE_DESC]) -> bool {
        let old = std::mem::take(&mut self.slots);
        if old.iter().any(|s| s.motion.is_some()) {
            if self.retired.len() >= RETIRED {
                self.retired.remove(0);
            }
            self.retired.push(old);
        }
        self.made_for = None;
        let like = |desc: &D3D12_RESOURCE_DESC| {
            let mut d = *desc;
            d.Alignment = 0;
            // Written by copies, read by the slides' shaders.
            d.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            d
        };
        for slot in &mut self.slots {
            let (Some(motion), Some(depth)) =
                (crate::dlssfg::texture(&like(descs[0]), REST), crate::dlssfg::texture(&like(descs[1]), REST))
            else {
                self.slots = Default::default();
                return false;
            };
            let mut made = Vec::with_capacity(surfaces.len());
            for desc in surfaces {
                let Some(t) = crate::dlssfg::texture(&like(desc), REST) else {
                    self.slots = Default::default();
                    return false;
                };
                made.push(t);
            }
            *slot = Slot { depth: Some(depth), motion: Some(motion), surfaces: made, frame: None, ready: None };
        }
        self.made_for = Some(key);
        self.render = [descs[0].Width as u32, descs[0].Height];
        tracing::info!(
            motion = format_args!("{}x{} format {}", key[0].0, key[0].1, key[0].2),
            depth = format_args!("{}x{} format {}", key[1].0, key[1].1, key[1].2),
            surfaces = surfaces.len(),
            "Mud-Vision: copies of the next frame's motion and depth made"
        );
        true
    }
}

/// Why a copy was not recorded (since the start; the report's lines and tests).
static SKIPPED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const SKIP_UNKNOWN: usize = 0;
const SKIP_UNPROVEN: usize = 1;
const SKIP_REMADE: usize = 2;
const SKIP_FAILED: usize = 3;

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
    let (motion, depth, surfaces) = {
        let l = learned();
        let Some(motion) = l.motion.clone() else { return skip(SKIP_UNKNOWN) };
        let Some(depth) = l.depth.clone().or_else(|| l.fsr_depth.clone()) else { return skip(SKIP_UNKNOWN) };
        if !l.verdicts.copy_ok(ptr(&motion)) {
            return skip(SKIP_UNPROVEN);
        }
        let surfaces = if super::fill::wanted() { l.surfaces.clone() } else { Vec::new() };
        (motion, depth, surfaces)
    };
    // SAFETY: live resources.
    let (motion_desc, depth_desc) = unsafe { (motion.texture.GetDesc(), depth.texture.GetDesc()) };
    let surface_descs: Vec<_> = surfaces.iter().map(|s| unsafe { s.texture.GetDesc() }).collect();
    let key = [key_of(&motion_desc), key_of(&depth_desc)];
    let mut copies = copies_lock();
    let surfaces_fit = copies.slots[0].surfaces.len() == surfaces.len();
    if copies.made_for != Some(key) || !surfaces_fit {
        // Sizes changed (or the first frame): made now, used from the next frame.
        return if copies.remake(key, [&motion_desc, &depth_desc], &surface_descs) {
            skip(SKIP_REMADE)
        } else {
            skip(SKIP_FAILED)
        };
    }
    let slot = &mut copies.slots[slot_of(id)];
    let (Some(our_motion), Some(our_depth)) = (slot.motion.clone(), slot.depth.clone()) else {
        return skip(SKIP_FAILED);
    };
    slot.frame = Some(id);
    slot.ready = None;
    let ours: Vec<ID3D12Resource> = [our_motion.clone(), our_depth.clone()].into_iter().chain(slot.surfaces.iter().cloned()).collect();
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
        crate::barriers::record_textures(list, &back);
        list.ResourceBarrier(&out);
    }
    let _ = host;
    {
        let mut ring = super::frame::ring();
        if let Some(f) = ring.get_mut(id) {
            f.slot = slot_of(id) as u8;
        }
    }
    learned().verdicts.cut_at_phase += 1;
    true
}

/// The list's group signal arrived (HostList::after_group_signal): mv_ready(id) = sent.
pub(crate) fn copied(id: FrameId, sent: Sent) {
    {
        let mut copies = copies_lock();
        let slot = &mut copies.slots[slot_of(id)];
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
    let slot = &copies.slots[slot_of(id)];
    if slot.frame != Some(id) {
        return None;
    }
    Some(NextMotion {
        depth: slot.depth.clone()?,
        motion: slot.motion.clone()?,
        render: copies.render,
        scale: details.scale,
        inverted: details.inverted,
        ready: slot.ready?,
    })
}

/// M3 fill (`fill::surfaces_for`): frame `id`'s copied G-buffer surfaces (albedo, normal) once ready.
pub(crate) fn surfaces(id: FrameId) -> Option<[ID3D12Resource; 2]> {
    let copies = copies_lock();
    let slot = &copies.slots[slot_of(id)];
    if slot.frame != Some(id) || slot.ready.is_none() {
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
    let old = std::mem::take(&mut c.slots);
    if old.iter().any(|s| s.motion.is_some()) {
        if c.retired.len() >= RETIRED {
            c.retired.remove(0);
        }
        c.retired.push(old);
    }
    c.made_for = None;
}

/// Copies not recorded since the start: [targets unknown, unproven or mismatched, remade, failed].
#[allow(dead_code)] // (No event field carries it yet; for a later 1019/1008 field.)
pub(crate) fn skipped() -> [u64; 4] {
    std::array::from_fn(|i| SKIPPED[i].load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_alternates() {
        assert_eq!(slot_of(FrameId(0)), 0);
        assert_eq!(slot_of(FrameId(1)), 1);
        assert_eq!(slot_of(FrameId(2)), 0);
        assert_eq!(slot_of(FrameId(u64::MAX)), 1);
        // Frames N and N+1 never share a slot.
        for n in 0..100u64 {
            assert_ne!(slot_of(FrameId(n)), slot_of(FrameId(n + 1)));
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
        let d = details_of([2.0, -4.0], [1000, 500], true);
        assert_eq!(d.scale, [0.002, -0.008]);
        assert!(d.inverted);
        // A scale of 0 is 1; a size of 0 is 1.
        let d = details_of([0.0, 0.0], [0, 4], false);
        assert_eq!(d.scale, [1.0, 0.25]);
        assert!(!d.inverted);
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
