//! `CMAC_RT_STATE_LOG=1` (off unless set; 2026-12-23, lane rtstate): a
//! measurement of how the title's textures stand where the post effects and
//! water render phases read them, for the question of the post/water queue
//! (`research/one-engine/perf/post-water-queue.md` Q1/Q2): are render
//! targets read in the widened read layout (`crate::barriers` `side`:
//! SHADER_RESOURCE becomes GENERIC_READ with COPY_SOURCE), and do castable
//! lists or resource flags take AMD's target compression (DCC/HTILE) off
//! the post composite's target and inputs?
//!
//! CPU bookkeeping only, no work of the card's, and nothing at all with the
//! switch off (each hook asks [`on`], one byte). With it on, the render
//! phases are named (`cmac_hle::cardzones::phases_named`: the title's phase
//! call is detoured as with `CMAC_CARD_TIMES`), and:
//! - each texture entry of the title's barriers ([`entry`]) that takes a
//!   texture to a shader-read layout is counted, as widened where the host
//!   was given another layout or access than the title asked for, and of
//!   those the ones on a render-target or depth texture, and the ones in a
//!   watched phase ([`watched`]: post effects, water);
//! - a texture a watched phase reads (an entry to a read layout) or draws to
//!   (an entry to a target layout, a target or depth view set,
//!   [`target`]) is noted once: its host description (size, format,
//!   whether typeless, flags), its castable list, the layout and access the
//!   title asked at its first read entry against those the host was given,
//!   and the first program bound behind it on that thread ([`bound`]);
//! - the layer's own copies and reads of title textures ([`layer_use`]: its
//!   brackets, frame generation's input copies, cast views' copies) mark
//!   the texture.
//!
//! Every report (about 5 s, [`report`]) logs the widened entries a frame and
//! one line for each texture first noted since the last (once a texture),
//! and gives the black box events 896 (`rt_state_widened`) and 895
//! (`rt_state_texture`).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// Whether the measurement is on (`CMAC_RT_STATE_LOG`, the switch words of
/// `cmac_core::switch`): one byte once known (1 off, 2 on).
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Relaxed) {
        0 => {
            let enabled = cmac_core::switch::on("CMAC_RT_STATE_LOG");
            STATE.store(1 + u8::from(enabled), Relaxed);
            enabled
        }
        state => state == 2,
    }
}

// D3D12_BARRIER_LAYOUT values the title's read entries name.
const LAYOUT_GENERIC_READ: u32 = 1;
const LAYOUT_RENDER_TARGET: u32 = 2;
const LAYOUT_DEPTH_STENCIL_WRITE: u32 = 4;
const LAYOUT_DEPTH_STENCIL_READ: u32 = 5;
const LAYOUT_SHADER_RESOURCE: u32 = 6;
const LAYOUT_DIRECT_GENERIC_READ: u32 = 19;
const ACCESS_SHADER_RESOURCE: u32 = 0x80;
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
// D3D12_RESOURCE_FLAGS.
const FLAG_RENDER_TARGET: u32 = 0x1;
const FLAG_DEPTH_STENCIL: u32 = 0x2;

/// The black box event's `aux` bits ([`Noted::aux`]).
pub(crate) const AUX_TYPELESS: u16 = 1;
pub(crate) const AUX_WIDENED: u16 = 2;
pub(crate) const AUX_TARGET: u16 = 4;
pub(crate) const AUX_LAYER_COPIES_FROM: u16 = 8;
pub(crate) const AUX_LAYER_COPIES_TO: u16 = 16;
pub(crate) const AUX_CASTABLE: u16 = 32;
pub(crate) const AUX_LAYER_READS: u16 = 64;
pub(crate) const AUX_READ: u16 = 128;

/// [`layer_use`]'s bits.
const COPIES_FROM: u8 = 1;
const COPIES_TO: u8 = 2;
const READS: u8 = 4;

/// Most textures noted in a run (a pointer reused after a release is not
/// noted again: the measurement is of the first minutes).
const MOST_NOTED: usize = 4096;

/// Whether render phase `scope` (`phase N: <name>`) is one this watches:
/// post effects, water (the scene's water and the water surface).
pub(crate) fn watched(scope: Option<&str>) -> bool {
    scope.is_some_and(|s| {
        let name = s.split_once(": ").map_or(s, |(_, n)| n);
        name.contains("post effects") || name.contains("water")
    })
}

/// Whether a title entry to `layout` with `access` is a read by shaders.
pub(crate) fn is_read(layout: u32, access: u32) -> bool {
    matches!(layout, LAYOUT_SHADER_RESOURCE | LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ)
        && access != ACCESS_NO_ACCESS
        && (access == 0 || access & ACCESS_SHADER_RESOURCE != 0)
}

/// Whether the host was given another layout or access than the title asked.
pub(crate) fn widened(title: (u32, u32), host: (u32, u32)) -> bool {
    title != host
}

/// A texture as the host made it (`GetDesc`), with its castable list.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Desc {
    pub(crate) width: u64,
    pub(crate) height: u32,
    pub(crate) format: u32,
    pub(crate) flags: u32,
    pub(crate) casts: Box<[u32]>,
}

/// A texture a watched phase reads or draws to.
#[derive(Clone, Debug, Default)]
pub(crate) struct Noted {
    pub(crate) phase: &'static str,
    pub(crate) program: Option<Cow<'static, str>>,
    pub(crate) desc: Desc,
    /// The first read entry: the title's layout and access, the host's.
    pub(crate) read: Option<[u32; 4]>,
    /// Drawn to in the phase (a target layout, a target or depth view).
    pub(crate) target: bool,
    /// [`layer_use`]'s bits, at the line.
    pub(crate) layer: u8,
    logged: bool,
}

impl Noted {
    pub(crate) fn aux(&self) -> u16 {
        let mut aux = 0;
        if crate::barriers::typeless(self.desc.format) {
            aux |= AUX_TYPELESS;
        }
        if let Some(r) = self.read {
            aux |= AUX_READ;
            if widened((r[0], r[1]), (r[2], r[3])) {
                aux |= AUX_WIDENED;
            }
        }
        if self.target {
            aux |= AUX_TARGET;
        }
        if self.layer & COPIES_FROM != 0 {
            aux |= AUX_LAYER_COPIES_FROM;
        }
        if self.layer & COPIES_TO != 0 {
            aux |= AUX_LAYER_COPIES_TO;
        }
        if self.layer & READS != 0 {
            aux |= AUX_LAYER_READS;
        }
        if !self.desc.casts.is_empty() {
            aux |= AUX_CASTABLE;
        }
        aux
    }

    /// Its line (once a texture, [`report`]).
    pub(crate) fn line(&self) -> String {
        let d = &self.desc;
        let typed = if crate::barriers::typeless(d.format) { "typeless" } else { "typed" };
        let casts = if d.casts.is_empty() {
            "none".to_owned()
        } else {
            d.casts.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
        };
        let read = match self.read {
            Some([tl, ta, hl, ha]) => format!(
                "title asked {} ({}) -> used {} ({}){}",
                layout_name(tl),
                access_name(ta),
                layout_name(hl),
                access_name(ha),
                if widened((tl, ta), (hl, ha)) { " WIDENED" } else { "" }
            ),
            None => "no read entry".to_owned(),
        };
        let mut layer = Vec::new();
        if self.layer & COPIES_FROM != 0 {
            layer.push("copies from");
        }
        if self.layer & COPIES_TO != 0 {
            layer.push("copies to");
        }
        if self.layer & READS != 0 {
            layer.push("reads");
        }
        let layer = if layer.is_empty() { "none".to_owned() } else { layer.join(", ") };
        format!(
            "rt state (CMAC_RT_STATE_LOG): {} | {}{} | {}x{} format {} {typed} | flags {} | castable {casts} | {read} | \
             layer {layer}",
            self.phase,
            if self.target { "target of " } else { "read by " },
            self.program.as_deref().unwrap_or("(no program bound after it)"),
            d.width,
            d.height,
            d.format,
            flags_name(d.flags),
        )
    }
}

/// A layout's name.
pub(crate) fn layout_name(layout: u32) -> String {
    match layout {
        u32::MAX => "UNDEFINED".into(),
        0 => "COMMON".into(),
        LAYOUT_GENERIC_READ => "GENERIC_READ".into(),
        LAYOUT_RENDER_TARGET => "RENDER_TARGET".into(),
        3 => "UNORDERED_ACCESS".into(),
        LAYOUT_DEPTH_STENCIL_WRITE => "DEPTH_STENCIL_WRITE".into(),
        LAYOUT_DEPTH_STENCIL_READ => "DEPTH_STENCIL_READ".into(),
        LAYOUT_SHADER_RESOURCE => "SHADER_RESOURCE".into(),
        7 => "COPY_SOURCE".into(),
        8 => "COPY_DEST".into(),
        LAYOUT_DIRECT_GENERIC_READ => "DIRECT_GENERIC_READ".into(),
        n => format!("layout {n}"),
    }
}

fn bits(value: u32, names: &[(u32, &str)], zero: &str) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    let mut out: Vec<String> = names.iter().filter(|(b, _)| value & b != 0).map(|(_, n)| (*n).to_owned()).collect();
    let left = names.iter().fold(value, |v, (b, _)| v & !b);
    if left != 0 {
        out.push(format!("{left:#x}"));
    }
    out.join("|")
}

/// An access's names.
pub(crate) fn access_name(access: u32) -> String {
    bits(
        access,
        &[
            (0x4, "RENDER_TARGET"),
            (0x8, "UNORDERED_ACCESS"),
            (0x10, "DEPTH_STENCIL_WRITE"),
            (0x20, "DEPTH_STENCIL_READ"),
            (ACCESS_SHADER_RESOURCE, "SHADER_RESOURCE"),
            (0x400, "COPY_DEST"),
            (0x800, "COPY_SOURCE"),
            (ACCESS_NO_ACCESS, "NO_ACCESS"),
        ],
        "COMMON",
    )
}

/// Resource flags' names (the four the question asks about by name).
pub(crate) fn flags_name(flags: u32) -> String {
    bits(
        flags,
        &[
            (FLAG_RENDER_TARGET, "ALLOW_RENDER_TARGET"),
            (FLAG_DEPTH_STENCIL, "ALLOW_DEPTH_STENCIL"),
            (0x4, "ALLOW_UNORDERED_ACCESS"),
            (0x8, "DENY_SHADER_RESOURCE"),
            (0x20, "ALLOW_SIMULTANEOUS_ACCESS"),
        ],
        "NONE",
    )
}

/// Counts since the last report: read entries, of them widened, of those on
/// a target or depth texture, and in a watched phase; frames.
static READS_SEEN: AtomicU64 = AtomicU64::new(0);
static WIDENED: AtomicU64 = AtomicU64::new(0);
static WIDENED_TARGETS: AtomicU64 = AtomicU64::new(0);
static WIDENED_WATCHED: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

static NOTED: Mutex<Option<HashMap<usize, Noted>>> = Mutex::new(None);
static LAYER: Mutex<Option<HashMap<usize, u8>>> = Mutex::new(None);

thread_local! {
    /// Textures noted on this thread that no program was bound behind yet.
    static PENDING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

fn desc_of(copy: &crate::resource::HostTexture) -> Desc {
    // SAFETY: a plain query of a live resource.
    let d = unsafe { copy.texture.GetDesc() };
    Desc { width: d.Width, height: d.Height, format: d.Format.0 as u32, flags: d.Flags.0 as u32, casts: copy.casts().into() }
}

/// Notes `copy` in the current watched phase, with `f` changing its note.
fn note(copy: &crate::resource::HostTexture, phase: &'static str, f: impl FnOnce(&mut Noted)) {
    use windows::core::Interface;
    let key = copy.texture.as_raw() as usize;
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(HashMap::new);
    let fresh = !noted.contains_key(&key);
    if fresh && noted.len() >= MOST_NOTED {
        return;
    }
    let n = noted.entry(key).or_insert_with(|| Noted { phase, desc: desc_of(copy), ..Default::default() });
    if n.logged {
        return;
    }
    f(n);
    if n.program.is_none() {
        PENDING.with_borrow_mut(|p| {
            if !p.contains(&key) {
                p.push(key);
            }
        });
    }
}

/// A title texture entry (`crate::barriers` `Read::texture`): the layout
/// and access the title asked after it, and those the host was given.
pub(crate) fn entry(copy: &crate::resource::HostTexture, title: (u32, u32), host: (u32, u32)) {
    let scope = crate::cardzones::scope();
    let in_phase = watched(scope);
    if is_read(title.0, title.1) {
        READS_SEEN.fetch_add(1, Relaxed);
        if widened(title, host) {
            WIDENED.fetch_add(1, Relaxed);
            if copy.flags() & (FLAG_RENDER_TARGET | FLAG_DEPTH_STENCIL) != 0 {
                WIDENED_TARGETS.fetch_add(1, Relaxed);
            }
            if in_phase {
                WIDENED_WATCHED.fetch_add(1, Relaxed);
            }
        }
        if let (true, Some(phase)) = (in_phase, scope) {
            note(copy, phase, |n| {
                n.read.get_or_insert([title.0, title.1, host.0, host.1]);
            });
        }
    } else if let (true, Some(phase)) = (in_phase, scope)
        && matches!(title.0, LAYOUT_RENDER_TARGET | LAYOUT_DEPTH_STENCIL_WRITE | LAYOUT_DEPTH_STENCIL_READ)
    {
        note(copy, phase, |n| n.target = true);
    }
}

/// A target or depth view set on a draw (`crate::draw` `targets_viewed`),
/// of title texture `resource`.
pub(crate) fn target(resource: crate::object::This) {
    let scope = crate::cardzones::scope();
    let (true, Some(phase)) = (watched(scope), scope) else { return };
    let Some(copy) = crate::resource::host_copy_made(resource) else { return };
    note(&copy, phase, |n| n.target = true);
}

/// A pipeline bound on this thread (`crate::draw` `bind_variant`): the
/// program of the textures noted here since the last.
pub(crate) fn bound(program: impl FnOnce() -> Cow<'static, str>) {
    let keys = PENDING.with_borrow_mut(std::mem::take);
    if keys.is_empty() {
        return;
    }
    let program = program();
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let Some(noted) = noted.as_mut() else { return };
    for k in keys {
        if let Some(n) = noted.get_mut(&k) {
            n.program.get_or_insert_with(|| program.clone());
        }
    }
}

/// The layer copies from (`access` COPY_SOURCE), into (COPY_DEST) or reads
/// with its shaders (SHADER_RESOURCE) host texture `texture`.
pub(crate) fn layer_use(texture: usize, access: u32) {
    let bit = match access {
        0x800 => COPIES_FROM,
        0x400 => COPIES_TO,
        _ => READS,
    };
    let mut layer = LAYER.lock().unwrap_or_else(|e| e.into_inner());
    let layer = layer.get_or_insert_with(HashMap::new);
    if layer.len() < MOST_NOTED || layer.contains_key(&texture) {
        *layer.entry(texture).or_insert(0) |= bit;
    }
}

/// A title present (`crate::host`'s frame meter).
#[inline(always)]
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// The counts line.
pub(crate) fn counts_line(reads: u64, widened: u64, targets: u64, watched: u64, frames: u64) -> String {
    let f = frames.max(1) as f64;
    format!(
        "rt state (CMAC_RT_STATE_LOG): over {frames} frames, a frame: {:.1} texture entries to a shader-read layout, \
         {:.1} of them widened (another layout or access on the host), {:.1} of those on render-target or depth \
         textures, {:.1} in post effects and water",
        reads as f64 / f,
        widened as f64 / f,
        targets as f64 / f,
        watched as f64 / f
    )
}

/// Every second from the host's report; every 5 s: the counts, and the
/// textures first noted since.
pub(crate) fn report() {
    if !on() {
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
    let frames = FRAMES.swap(0, Relaxed);
    let reads = READS_SEEN.swap(0, Relaxed);
    let widened = WIDENED.swap(0, Relaxed);
    let targets = WIDENED_TARGETS.swap(0, Relaxed);
    let in_watched = WIDENED_WATCHED.swap(0, Relaxed);
    if frames == 0 {
        return;
    }
    crate::overlay::record::logged("RTSTATE", counts_line(reads, widened, targets, in_watched, frames));
    let bb_on = mudskipper_blackbox::running();
    if bb_on {
        let x10 = |n: u64| (n * 10 + frames / 2) / frames;
        crate::blackbox::note_rt_state_widened([x10(widened), x10(targets), x10(in_watched), frames]);
    }
    let layer = LAYER.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
    let mut fresh: Vec<Noted> = Vec::new();
    {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        let Some(noted) = noted.as_mut() else { return };
        for (key, n) in noted.iter_mut().filter(|(_, n)| !n.logged) {
            n.logged = true;
            n.layer = layer.get(key).copied().unwrap_or(0);
            fresh.push(n.clone());
        }
    }
    fresh.sort_by(|a, b| a.phase.cmp(b.phase).then_with(|| a.program.cmp(&b.program)));
    for n in &fresh {
        crate::overlay::record::logged("RTSTATE", n.line());
        if bb_on {
            crate::blackbox::note_rt_state_texture(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_phases_are_post_effects_and_water() {
        assert!(watched(Some("phase 15: scene, post effects")));
        assert!(watched(Some("phase 11: scene, water")));
        assert!(watched(Some("phase 17: water surface")));
        assert!(!watched(Some("phase 1: lighting")));
        assert!(!watched(Some("phase 99")));
        assert!(!watched(None));
    }

    #[test]
    fn read_entries_and_widening() {
        assert!(is_read(LAYOUT_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE));
        assert!(is_read(LAYOUT_GENERIC_READ, 0));
        assert!(!is_read(LAYOUT_SHADER_RESOURCE, ACCESS_NO_ACCESS));
        assert!(!is_read(LAYOUT_RENDER_TARGET, 0x4));
        assert!(!is_read(LAYOUT_GENERIC_READ, 0x800));
        assert!(widened((6, 0x80), (1, 0x880)));
        assert!(!widened((1, 0), (1, 0)));
    }

    #[test]
    fn names() {
        assert_eq!(layout_name(6), "SHADER_RESOURCE");
        assert_eq!(layout_name(u32::MAX), "UNDEFINED");
        assert_eq!(layout_name(42), "layout 42");
        assert_eq!(access_name(0x880), "SHADER_RESOURCE|COPY_SOURCE");
        assert_eq!(access_name(0), "COMMON");
        assert_eq!(flags_name(0x5), "ALLOW_RENDER_TARGET|ALLOW_UNORDERED_ACCESS");
        assert_eq!(flags_name(0x21), "ALLOW_RENDER_TARGET|ALLOW_SIMULTANEOUS_ACCESS");
        assert_eq!(flags_name(0x40), "0x40");
        assert_eq!(flags_name(0), "NONE");
    }

    #[test]
    fn a_widened_composite_input_line_and_aux() {
        let n = Noted {
            phase: "phase 15: scene, post effects",
            program: Some("draws + VS 7affbd5bbaa830f3 + PS 6318f669e4f17d65".into()),
            desc: Desc { width: 2560, height: 1440, format: 9, flags: 0x5, casts: vec![10, 13].into() },
            read: Some([6, 0x80, 1, 0x880]),
            target: false,
            layer: COPIES_FROM,
            logged: false,
        };
        assert_eq!(
            n.line(),
            "rt state (CMAC_RT_STATE_LOG): phase 15: scene, post effects | read by draws + VS 7affbd5bbaa830f3 + PS \
             6318f669e4f17d65 | 2560x1440 format 9 typeless | flags ALLOW_RENDER_TARGET|ALLOW_UNORDERED_ACCESS | \
             castable 10,13 | title asked SHADER_RESOURCE (SHADER_RESOURCE) -> used GENERIC_READ \
             (SHADER_RESOURCE|COPY_SOURCE) WIDENED | layer copies from"
        );
        assert_eq!(n.aux(), AUX_TYPELESS | AUX_READ | AUX_WIDENED | AUX_LAYER_COPIES_FROM | AUX_CASTABLE);
        let t = Noted { phase: "phase 15: scene, post effects", target: true, desc: Desc { format: 10, ..Default::default() }, ..Default::default() };
        assert!(t.line().contains("| target of (no program bound after it) | 0x0 format 10 typed | flags NONE | castable none | no read entry | layer none"), "{}", t.line());
        assert_eq!(t.aux(), AUX_TARGET);
    }

    #[test]
    fn counts_line_is_per_frame() {
        let l = counts_line(3000, 2000, 500, 300, 100);
        assert!(l.contains("over 100 frames"), "{l}");
        assert!(l.contains("30.0 texture entries"), "{l}");
        assert!(l.contains("20.0 of them widened"), "{l}");
        assert!(l.contains("5.0 of those on render-target or depth"), "{l}");
        assert!(l.contains("3.0 in post effects and water"), "{l}");
    }
}
