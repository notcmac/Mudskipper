//! L-K6 of the cut plan (2026-12-25): two cuts in the twin layer of a depth texture with a
//! stencil plane (`crate::resource::Twin`, `crate::host::HostList::twin_in`/`twin_out`). AMD
//! cards alone, each off unless asked:
//!
//! - `CMAC_AMD_TWIN_CLEAN=1` (part (a), the clean flag): the copy of the stencil plane into its
//!   twin (`twin_in`) is left out where the twin provably holds those bytes already: the list's
//!   last copy out of the twin (`twin_out`) gave the plane the twin's bytes, and nothing since
//!   could have written either side ([`Marks`]).
//! - `CMAC_AMD_TWIN_STENCILREF=1` (part (b)): the copy out of a stencil twin is drawn by the pass
//!   that draws the depth plane's twin into the plane (`crate::host`'s `record_plane_pass`), its
//!   pixel shader also reading the stencil twin as R8_UINT and giving it as SV_StencilRef
//!   (stencil "always", "replace", masks 0xFF), in place of two buffer copies and three buffer
//!   barriers. Only where the card takes SV_StencilRef from a pixel shader
//!   (`PSSpecifiedStencilRefSupported`, said once), the depth plane's twin is made, the texture
//!   is not multisampled and the pass's pipeline was made; elsewhere the copies, as before.
//!
//! **What a skipped copy rests on (part (a)).** A mark is set for a stencil twin when its copy
//! out is recorded whole on a list (not left out idle by `CMAC_TWIN_ASKED_GATE`). The copy into
//! the twin later in the same recording of the same list is left out only while the mark is
//! clean; any of these makes it dirty, with its reason (counted at the copy in, [`Keep`]):
//!
//! - a barrier entry of the title's names the depth texture and leaves it in a layout in which it
//!   can be written (anything but the read-only layouts of [`write_free`]: unordered access, the
//!   common ones, depth write, copy or resolve destination, the undefined layout), takes it out of
//!   the undefined layout, or carries the discard flag ([`entry_dirties`]; a legacy transition is
//!   such an entry too); the copy out's own entry counts as well, so a copy out into such a
//!   layout sets no clean mark. The title's shaders write the twin only through unordered access
//!   views of the depth texture, which D3D12 lets them use only in such a layout ([`Keep::Layout`]);
//! - a command of the list uses the depth texture in a state that writes it (`HostList::uses`:
//!   copy and resolve destinations, clears, depth writes, unordered access through a view the draw
//!   or dispatch walked) ([`Keep::Write`]);
//! - the depth texture is bound as a depth target at all, read-only or not ([`Keep::Bound`]);
//! - for a depth texture in the alias pool (`crate::poolheap`), another member of the pool taken
//!   into use (a barrier entry out of the undefined layout), and any legacy aliasing barrier for
//!   every mark ([`Keep::Alias`]);
//! - and the copy in names a range, not the whole texture ([`Keep::Range`]).
//!
//! A copy in with no mark of its list (the copy out was in another list, or there was none since
//! the list was opened) keeps the copy ([`Keep::NoOut`]): lists recorded on other threads run in
//! an order recording does not know. The one host queue runs a list's commands in the order they
//! were recorded, so what runs between a copy out and a copy in of one list is what the list
//! recorded between them.
//!
//! What this cannot see, and rests on D3D12's rules instead: a write of a shader through an
//! unordered access view of the depth texture while the title holds the texture in a read-only
//! layout (D3D12 does not allow it; a view the draw walked is counted as a write all the same), and
//! the memory of an alias pool member that the title uses while another member of its pages is
//! in use (D3D12 does not allow that either).
//!
//! Counted every report (about 5 s): `twin cuts` (the copies in left out, those kept by reason,
//! the copies out drawn by the pass and those left to the copies by reason) and the black box's
//! `twin_cut` (975).

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Part (a)'s switch.
pub(crate) const CLEAN: &str = "CMAC_AMD_TWIN_CLEAN";
/// Part (b)'s switch.
pub(crate) const STENCIL_REF: &str = "CMAC_AMD_TWIN_STENCILREF";

/// Why a copy into a stencil twin was kept (part (a)).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Keep {
    /// No copy out of the twin on this list since it was opened.
    NoOut = 0,
    /// The depth texture was left in, or taken to, a layout in which it can be written.
    Layout = 1,
    /// A command of the list uses the depth texture in a state that writes it.
    Write = 2,
    /// The depth texture was bound as a depth target.
    Bound = 3,
    /// Another member of the alias pool was taken into use, or a legacy aliasing barrier.
    Alias = 4,
    /// The copy in names a range of the texture.
    Range = 5,
}

/// The reasons' number.
const KEEPS: usize = 6;

/// Their names, for the line.
const KEEP_NAMES: [&str; KEEPS] = ["no out in the list", "layout", "written", "bound as depth", "alias", "range"];

/// Why a copy out of a stencil twin was left to the buffer copies with part (b) on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Copies {
    /// The depth plane's twin is not made: no pass runs.
    NoPlane = 0,
    /// The texture is multisampled.
    Samples = 1,
    /// The pass's pipeline with a stencil output was refused.
    Pipeline = 2,
}

const COPIES: usize = 3;

const COPIES_NAMES: [&str; COPIES] = ["no depth-plane twin", "multisampled", "no pipeline"];

/// The D3D12 layouts in which a depth texture is only read: generic read, depth read, shader
/// resource, copy and resolve source, and the queue-specific forms of the first ones. The common
/// layout is not among them (it takes copies in).
pub(crate) fn write_free(layout: u32) -> bool {
    matches!(layout, 1 | 5 | 6 | 7 | 9 | 19 | 21 | 22 | 25 | 27 | 28)
}

/// The title's discard flag on a texture barrier entry (`D3D12_TEXTURE_BARRIER_FLAG_DISCARD`).
pub(crate) const DISCARD: u32 = 1;

/// Whether a barrier entry of a depth texture with a stencil twin, from layout `from` to `to`
/// with `flags`, makes its mark dirty (the entry into unordered access that a copy in stands
/// behind is not asked): it leaves the texture where it can be written, discards it, or takes it
/// out of the undefined layout (its bytes are undefined from there).
pub(crate) fn entry_dirties(from: u32, to: u32, flags: u32) -> bool {
    flags & DISCARD != 0 || from == u32::MAX || !write_free(to)
}

#[cold]
fn switch_on(name: &str, what: &str) -> bool {
    let asked = cmac_core::switch::on(name);
    let on = asked && crate::hwinfo::amd_card();
    if on {
        tracing::info!("twin cuts: {what} ({name}, L-K6; AMD cards only)");
    } else if asked {
        tracing::info!("twin cuts: {name} is for AMD cards alone; off on this card");
    }
    on
}

/// Part (a): `CMAC_AMD_TWIN_CLEAN=1` on an AMD card, read once.
#[inline]
pub(crate) fn clean_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch_on(CLEAN, "a copy into a stencil twin that holds the bytes already is left out"))
}

/// Part (b): `CMAC_AMD_TWIN_STENCILREF=1` on an AMD card that takes SV_StencilRef from a pixel
/// shader, read once (with a made host).
pub(crate) fn stencil_ref_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    if let Some(&on) = ON.get() {
        return on;
    }
    let Some(host) = crate::host::host_if_initialized() else { return false };
    *ON.get_or_init(|| {
        if !switch_on(STENCIL_REF, "a stencil twin is drawn into its plane by SV_StencilRef") {
            return false;
        }
        let supported = stencil_ref_supported(&host.device);
        tracing::info!(
            supported = ?supported,
            "twin cuts: PSSpecifiedStencilRefSupported {} ({STENCIL_REF}{})",
            supported.is_some_and(|s| s),
            if supported == Some(true) { "" } else { " stays off: the buffer copies, as before" }
        );
        supported == Some(true)
    })
}

/// The card's `PSSpecifiedStencilRefSupported`; `None` where its options could not be read.
fn stencil_ref_supported(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Option<bool> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS};
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .ok()?;
    Some(options.PSSpecifiedStencilRefSupported.as_bool())
}

/// One stencil twin's mark on a list: the twin, its depth texture and its colour texture (host
/// pointers), whether the depth texture lies in the alias pool, and `None` while clean, else the
/// first reason it was made dirty.
#[derive(Clone, Copy, Debug)]
struct Mark {
    twin: usize,
    depth: usize,
    colour: usize,
    pooled: bool,
    dirty: Option<Keep>,
}

/// The clean flags of one list's recording: the state machine of part (a), on host pointers
/// only.
#[derive(Default, Debug)]
pub(crate) struct Marks {
    marks: Vec<Mark>,
}

impl Marks {
    fn dirty_where(&mut self, why: Keep, mut hit: impl FnMut(&Mark) -> bool) {
        for m in &mut self.marks {
            if m.dirty.is_none() && hit(m) {
                m.dirty = Some(why);
            }
        }
    }

    /// A whole copy out of stencil twin `twin` (of depth texture `depth`, colour texture
    /// `colour`) was recorded: the two hold the same bytes, clean.
    pub(crate) fn out(&mut self, twin: usize, depth: usize, colour: usize, pooled: bool) {
        let mark = Mark { twin, depth, colour, pooled, dirty: None };
        match self.marks.iter_mut().find(|m| m.twin == twin) {
            Some(m) => *m = mark,
            None => self.marks.push(mark),
        }
    }

    /// A barrier entry leaves depth texture `depth` in a layout in which it can be written, or
    /// discards it.
    pub(crate) fn layout(&mut self, depth: usize) {
        self.dirty_where(Keep::Layout, |m| m.depth == depth);
    }

    /// A command uses host texture `texture` in a state that writes it.
    pub(crate) fn written(&mut self, texture: usize) {
        self.dirty_where(Keep::Write, |m| m.depth == texture || m.colour == texture);
    }

    /// Depth texture `depth` is bound as a depth target.
    pub(crate) fn bound(&mut self, depth: usize) {
        self.dirty_where(Keep::Bound, |m| m.depth == depth);
    }

    /// Alias pool member `member` is taken into use: every other pooled depth texture's mark is
    /// dirty. `None` (a legacy aliasing barrier): every mark.
    pub(crate) fn aliased(&mut self, member: Option<usize>) {
        self.dirty_where(Keep::Alias, |m| match member {
            Some(member) => m.pooled && m.depth != member,
            None => true,
        });
    }

    /// The copy into stencil twin `twin` is about to be recorded (`whole`: of the whole
    /// texture): `Ok` where it can be left out, else why it is kept. Either way the twin's mark
    /// goes: from here its shaders may write it.
    pub(crate) fn take_in(&mut self, twin: usize, whole: bool) -> Result<(), Keep> {
        let Some(at) = self.marks.iter().position(|m| m.twin == twin) else {
            return Err(Keep::NoOut);
        };
        let mark = self.marks.swap_remove(at);
        match mark.dirty {
            Some(why) => Err(why),
            None if !whole => Err(Keep::Range),
            None => Ok(()),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }
}

/// A list's [`Marks`] (`crate::host::HostList`), with a flag read without the lock: every hook
/// with no mark on the list costs one load.
#[derive(Default)]
pub(crate) struct ListMarks {
    any: AtomicBool,
    marks: Mutex<Marks>,
}

impl ListMarks {
    fn with(&self, f: impl FnOnce(&mut Marks)) {
        if !self.any.load(Relaxed) {
            return;
        }
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut marks);
    }

    /// The list is opened for a new recording: no marks.
    pub(crate) fn clear(&self) {
        if self.any.swap(false, Relaxed) {
            *self.marks.lock().unwrap_or_else(|e| e.into_inner()) = Marks::default();
        }
    }

    pub(crate) fn out(&self, twin: usize, depth: usize, colour: usize, pooled: bool) {
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        marks.out(twin, depth, colour, pooled);
        self.any.store(true, Relaxed);
    }

    #[inline]
    pub(crate) fn layout(&self, depth: usize) {
        self.with(|m| m.layout(depth));
    }

    #[inline]
    pub(crate) fn written(&self, texture: usize) {
        self.with(|m| m.written(texture));
    }

    #[inline]
    pub(crate) fn bound(&self, depth: usize) {
        self.with(|m| m.bound(depth));
    }

    #[inline]
    pub(crate) fn aliased(&self, member: Option<usize>) {
        self.with(|m| m.aliased(member));
    }

    pub(crate) fn take_in(&self, twin: usize, whole: bool) -> Result<(), Keep> {
        if !self.any.load(Relaxed) {
            return Err(Keep::NoOut);
        }
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        let taken = marks.take_in(twin, whole);
        if marks.is_empty() {
            self.any.store(false, Relaxed);
        }
        taken
    }

    /// Whether any mark stands (a pooled member's activation is looked for only then).
    #[inline]
    pub(crate) fn any(&self) -> bool {
        self.any.load(Relaxed)
    }
}

// ---- counts ----

static SKIPPED: AtomicU64 = AtomicU64::new(0);
static KEPT: [AtomicU64; KEEPS] = [const { AtomicU64::new(0) }; KEEPS];
static DRAWN: AtomicU64 = AtomicU64::new(0);
static COPIED: [AtomicU64; COPIES] = [const { AtomicU64::new(0) }; COPIES];
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// A copy into a stencil twin was left out (`Ok`) or kept, with part (a) on.
pub(crate) fn note_in(taken: Result<(), Keep>) {
    match taken {
        Ok(()) => SKIPPED.fetch_add(1, Relaxed),
        Err(why) => KEPT[why as usize].fetch_add(1, Relaxed),
    };
}

/// A copy out of a stencil twin was drawn by the pass (`Ok`) or left to the copies, with part
/// (b) on.
pub(crate) fn note_out(drawn: Result<(), Copies>) {
    match drawn {
        Ok(()) => DRAWN.fetch_add(1, Relaxed),
        Err(why) => COPIED[why as usize].fetch_add(1, Relaxed),
    };
}

/// A title present.
#[inline]
pub(crate) fn frame() {
    if clean_on() || stencil_ref_on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// One window's counts.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Window {
    skipped: u64,
    kept: [u64; KEEPS],
    drawn: u64,
    copied: [u64; COPIES],
    frames: u64,
}

fn line(w: &Window, on: (bool, bool)) -> String {
    let f = w.frames.max(1) as f64;
    let kept: Vec<String> =
        KEEP_NAMES.iter().zip(w.kept).map(|(name, n)| format!("{name} {:.2}", n as f64 / f)).collect();
    let copied: Vec<String> =
        COPIES_NAMES.iter().zip(w.copied).map(|(name, n)| format!("{name} {:.2}", n as f64 / f)).collect();
    format!(
        "twin cuts (L-K6; {CLEAN} {}, {STENCIL_REF} {}) over {} frames, a frame: {:.2} copies into a stencil twin left \
         out (the twin held the bytes), {:.2} kept ({}); {:.2} copies out drawn by SV_StencilRef, {:.2} left to the \
         buffer copies ({})",
        if on.0 { "on" } else { "off" },
        if on.1 { "on" } else { "off" },
        w.frames,
        w.skipped as f64 / f,
        w.kept.iter().sum::<u64>() as f64 / f,
        kept.join(", "),
        w.drawn as f64 / f,
        w.copied.iter().sum::<u64>() as f64 / f,
        copied.join(", "),
    )
}

/// The black box's `twin_cut` (975): copies in left out (high 32) and kept (low 32); kept for no
/// out in the list, a layout, a write, a depth bind (16 bits each); kept for an alias, a range,
/// copies out drawn by the pass, left to the copies (16 bits each); the frames (high 32) and the
/// switches (bit 0 part (a), bit 1 part (b)).
fn event(w: &Window, on: (bool, bool)) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    [
        pack32(w.skipped, w.kept.iter().sum()),
        pack16([w.kept[0], w.kept[1], w.kept[2], w.kept[3]]),
        pack16([w.kept[4], w.kept[5], w.drawn, w.copied.iter().sum()]),
        pack32(w.frames, u64::from(on.0) | u64::from(on.1) << 1),
    ]
}

/// Every second from the host's report; every 5 s with a switch on: the line and the event.
pub(crate) fn report() {
    let on = (clean_on(), stencil_ref_on());
    if !(on.0 || on.1) {
        return;
    }
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let now = std::time::Instant::now();
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match *last {
            Some(l) if now.duration_since(l) < std::time::Duration::from_secs(5) => return,
            _ => *last = Some(now),
        }
    }
    let w = Window {
        skipped: SKIPPED.swap(0, Relaxed),
        kept: KEPT.each_ref().map(|k| k.swap(0, Relaxed)),
        drawn: DRAWN.swap(0, Relaxed),
        copied: COPIED.each_ref().map(|k| k.swap(0, Relaxed)),
        frames: FRAMES.swap(0, Relaxed),
    };
    if w.frames == 0 {
        return;
    }
    tracing::info!("{}", line(&w, on));
    if mudskipper_blackbox::running() {
        crate::blackbox::note_twin_cut(event(&w, on));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWIN: usize = 0x10;
    const DEPTH: usize = 0x20;
    const COLOUR: usize = 0x30;

    fn marked() -> Marks {
        let mut m = Marks::default();
        m.out(TWIN, DEPTH, COLOUR, false);
        m
    }

    #[test]
    fn an_in_after_a_clean_out_is_left_out_once() {
        let mut m = marked();
        assert_eq!(m.take_in(TWIN, true), Ok(()));
        // The mark went with the in: the next in copies.
        assert_eq!(m.take_in(TWIN, true), Err(Keep::NoOut));
        assert!(m.is_empty());
    }

    #[test]
    fn an_in_with_no_out_in_the_list_copies() {
        let mut m = Marks::default();
        assert_eq!(m.take_in(TWIN, true), Err(Keep::NoOut));
        let mut m = marked();
        assert_eq!(m.take_in(0x11, true), Err(Keep::NoOut));
        assert_eq!(m.take_in(TWIN, true), Ok(()));
    }

    #[test]
    fn every_writer_of_either_side_makes_it_dirty() {
        let cases: [(&dyn Fn(&mut Marks), Keep); 6] = [
            (&|m| m.layout(DEPTH), Keep::Layout),
            (&|m| m.written(DEPTH), Keep::Write),
            (&|m| m.written(COLOUR), Keep::Write),
            (&|m| m.bound(DEPTH), Keep::Bound),
            (&|m| m.aliased(None), Keep::Alias),
            (&|m| m.aliased(Some(DEPTH)), Keep::Alias),
        ];
        for (i, (write, why)) in cases.iter().enumerate() {
            let mut m = Marks::default();
            m.out(TWIN, DEPTH, COLOUR, true);
            write(&mut m);
            let taken = m.take_in(TWIN, true);
            // (A pooled texture's own activation is a layout entry of its own, not an alias.)
            if i == 5 {
                assert_eq!(taken, Ok(()), "case {i}");
            } else {
                assert_eq!(taken, Err(*why), "case {i}");
            }
        }
    }

    #[test]
    fn writes_of_other_textures_leave_it_clean() {
        let mut m = marked();
        m.layout(0x99);
        m.written(0x99);
        m.bound(0x99);
        // Not pooled: another member's activation does not reach it.
        m.aliased(Some(0x99));
        assert_eq!(m.take_in(TWIN, true), Ok(()));
    }

    #[test]
    fn a_pooled_depth_texture_is_dirty_when_another_member_is_taken_into_use() {
        let mut m = Marks::default();
        m.out(TWIN, DEPTH, COLOUR, true);
        m.aliased(Some(0x99));
        assert_eq!(m.take_in(TWIN, true), Err(Keep::Alias));
    }

    #[test]
    fn the_first_reason_stands_and_a_new_out_makes_it_clean_again() {
        let mut m = marked();
        m.bound(DEPTH);
        m.written(DEPTH);
        m.layout(DEPTH);
        assert_eq!(m.take_in(TWIN, true), Err(Keep::Bound));
        let mut m = marked();
        m.written(COLOUR);
        m.out(TWIN, DEPTH, COLOUR, false);
        assert_eq!(m.take_in(TWIN, true), Ok(()));
    }

    #[test]
    fn a_range_copies_and_takes_the_mark() {
        let mut m = marked();
        assert_eq!(m.take_in(TWIN, false), Err(Keep::Range));
        assert_eq!(m.take_in(TWIN, true), Err(Keep::NoOut));
    }

    #[test]
    fn two_twins_are_apart() {
        let mut m = marked();
        m.out(0x40, 0x50, 0x60, false);
        m.written(0x50);
        assert_eq!(m.take_in(TWIN, true), Ok(()));
        assert_eq!(m.take_in(0x40, true), Err(Keep::Write));
    }

    #[test]
    fn a_list_s_marks_clear_and_cost_nothing_without_one() {
        let l = ListMarks::default();
        assert!(!l.any());
        l.written(DEPTH);
        assert_eq!(l.take_in(TWIN, true), Err(Keep::NoOut));
        l.out(TWIN, DEPTH, COLOUR, false);
        assert!(l.any());
        l.clear();
        assert!(!l.any());
        assert_eq!(l.take_in(TWIN, true), Err(Keep::NoOut));
        l.out(TWIN, DEPTH, COLOUR, false);
        l.layout(0x99);
        assert_eq!(l.take_in(TWIN, true), Ok(()));
        assert!(!l.any(), "the last mark taken leaves the flag down");
        l.out(TWIN, DEPTH, COLOUR, false);
        l.bound(DEPTH);
        assert_eq!(l.take_in(TWIN, true), Err(Keep::Bound));
    }

    #[test]
    fn only_read_only_layouts_are_write_free() {
        // D3D12_BARRIER_LAYOUT: generic read, depth read, shader resource, copy source, resolve
        // source, and the direct and compute queue's read-only forms.
        for layout in [1, 5, 6, 7, 9, 19, 21, 22, 25, 27, 28] {
            assert!(write_free(layout), "{layout}");
        }
        // Common, render target, unordered access, depth write, copy and resolve destination,
        // the queues' common, unordered access and copy destination forms, undefined.
        for layout in [0, 2, 3, 4, 8, 10, 18, 20, 23, 24, 26, 29, 30, 31, u32::MAX, u32::MAX - 1] {
            assert!(!write_free(layout), "{layout}");
        }
    }

    /// The pass's pixel shaders with SV_StencilRef compile for ps_5_1 with the system's compiler,
    /// as the pass makes them (`crate::host`'s `PlanePass::make`).
    #[test]
    fn the_stencil_pixel_shaders_compile() {
        use windows::core::s;
        for source in [crate::host::PLANE_STEPS_STENCIL, crate::host::PLANE_FLOATS_STENCIL] {
            let code = crate::host::compile(source, s!("plane"), s!("ps_5_1"));
            assert!(code.as_ref().is_ok_and(|c| !c.is_empty()), "{code:?}");
        }
    }

    #[test]
    fn entries_dirty_where_the_texture_can_be_written_or_its_bytes_go() {
        const UAV: u32 = 3;
        const DEPTH_WRITE: u32 = 4;
        const DEPTH_READ: u32 = 5;
        const SHADER_RESOURCE: u32 = 6;
        const UNDEFINED: u32 = u32::MAX;
        // A copy out into a read-only layout, and read-only moves after it: clean.
        assert!(!entry_dirties(UAV, SHADER_RESOURCE, 0));
        assert!(!entry_dirties(SHADER_RESOURCE, DEPTH_READ, 0));
        assert!(!entry_dirties(DEPTH_READ, DEPTH_READ, 0));
        // Into a layout that writes, out of the undefined one, or discarded: dirty.
        assert!(entry_dirties(UAV, DEPTH_WRITE, 0));
        assert!(entry_dirties(SHADER_RESOURCE, UAV, 0));
        assert!(entry_dirties(UAV, UAV, 0));
        assert!(entry_dirties(UNDEFINED, SHADER_RESOURCE, 0));
        assert!(entry_dirties(SHADER_RESOURCE, UNDEFINED, 0));
        assert!(entry_dirties(SHADER_RESOURCE, DEPTH_READ, DISCARD));
        assert!(entry_dirties(UAV, 0, 0));
    }

    #[test]
    fn the_line_and_event_count_by_reason() {
        let w = Window { skipped: 30, kept: [10, 2, 0, 1, 0, 0], drawn: 20, copied: [0, 0, 1], frames: 10 };
        let l = line(&w, (true, true));
        assert!(l.contains("CMAC_AMD_TWIN_CLEAN on, CMAC_AMD_TWIN_STENCILREF on) over 10 frames"), "{l}");
        assert!(l.contains("3.00 copies into a stencil twin left out"), "{l}");
        assert!(l.contains("1.30 kept (no out in the list 1.00, layout 0.20, written 0.00, bound as depth 0.10"), "{l}");
        assert!(l.contains("2.00 copies out drawn by SV_StencilRef, 0.10 left to the buffer copies"), "{l}");
        let e = event(&w, (true, false));
        assert_eq!(e[0], (30 << 32) | 13);
        assert_eq!(e[1], 0x000A_0002_0000_0001);
        assert_eq!(e[2], 0x0000_0000_0014_0001);
        assert_eq!(e[3], (10 << 32) | 1);
    }
}
