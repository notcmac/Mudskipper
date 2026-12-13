//! The HUD-less picture of a frame: the first copy taken for it
//! (`MUD_FRAMEGEN_HUD_FIRST=1`; unset: the last one, in one texture every
//! copy overwrites, as before; off by default since the 2026-12-06 evening
//! merge, plan rule 1).
//!
//! `crate::framegen::capture_hudless` copies the presented picture before
//! each UI composite, one copy a list. Where the title composites its UI in
//! more than one list a frame, the copy before a later composite already has
//! the earlier UI in it: in our in-between frames the health bars and the
//! money moved with the scene and broke up on a fast turn while the minimap
//! stayed still (recording 2026-12-06 10:00:34). As larp's `hudless.rs`
//! does: each copy goes to a texture of its own (up to [`SLOTS`], made as
//! they are needed), is named at its list's submission with the present
//! count then, and the present takes the first submitted for it; the one it
//! took stays untouched until the next present, the others are let go.
//!
//! Every five seconds while a recording is made with frame generation, a
//! HUDLESS line says how many copies a frame were taken (both ways), which
//! tells whether the title composites its UI more than once a frame.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// The first copy a frame with `MUD_FRAMEGEN_HUD_FIRST=1` (or `on`).
/// Mudskipper(1) had it on by default after recording 14:02 of 2026-12-06
/// (the HUD right in every in-between frame, one card); off unless set since
/// the evening merge that day (plan rule 1: on by default only after an A/B
/// on an AMD and an NVIDIA card).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch(std::env::var("MUD_FRAMEGEN_HUD_FIRST").ok().as_deref()))
}

fn switch(value: Option<&str>) -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// The most copies in their own textures at once.
// (8 since 2026-12-12: with the in-between frames on their own lane and
// the presents on their own queue all four were busy at times, and the frame
// had no HUD-less picture.)
const SLOTS: usize = 8;
/// A copy recorded this many copies ago whose list was never submitted is
/// let go.
const STALE: u64 = 16;

/// Which texture each copy is in, by where the copy stands (no textures:
/// the tests').
#[derive(Default)]
struct Ring {
    /// Textures made so far.
    made: usize,
    /// Copies recorded and not submitted: list, slot, copy number.
    pending: Vec<(usize, usize, u64)>,
    /// Copies submitted and not presented: slot, the present count at the
    /// submission; in submission order.
    submitted: Vec<(usize, u64)>,
    /// The slot the last present took.
    held: Option<usize>,
    copies: u64,
    /// With `keep_back` (`crate::interp::last_hudless_on`, MUD_FG_LAST_HUDLESS:
    /// our frame generation reads the last frame, and the one before it,
    /// where this keeps them): the slots the two presents before the last
    /// took, held as long.
    keep_back: bool,
    back: [Option<usize>; 2],
}

impl Ring {
    /// A slot for the copy recorded on `list`: a free one, or a new one
    /// (true) while fewer than [`SLOTS`] are made; none when all are busy.
    /// A list recorded again before its submission has the new copy only.
    fn take(&mut self, list: usize) -> Option<(usize, bool)> {
        self.copies += 1;
        let copy = self.copies;
        self.pending.retain(|&(l, _, n)| l != list && copy - n < STALE);
        let busy = |s: usize| {
            self.held == Some(s)
                || self.back.contains(&Some(s))
                || self.submitted.iter().any(|&(t, _)| t == s)
                || self.pending.iter().any(|p| p.1 == s)
        };
        let (slot, new) = match (0..self.made).find(|&s| !busy(s)) {
            Some(s) => (s, false),
            None if self.made < SLOTS => {
                self.made += 1;
                (self.made - 1, true)
            }
            None => return None,
        };
        self.pending.push((list, slot, copy));
        Some((slot, new))
    }

    /// The new slot [`Self::take`] gave `list` could not be made.
    fn unmade(&mut self, list: usize) {
        self.pending.retain(|p| p.0 != list);
        self.made -= 1;
    }

    /// `list` was submitted when `presents` presents had been made.
    fn submitted(&mut self, list: usize, presents: u64) {
        if let Some(i) = self.pending.iter().position(|p| p.0 == list) {
            let (_, slot, _) = self.pending.remove(i);
            self.submitted.push((slot, presents));
        }
    }

    /// At a present: the first copy submitted since the last present (of
    /// the newest present count, should a present have taken none), held
    /// till the next present; the others let go.
    fn presented(&mut self) -> Option<usize> {
        let newest = self.submitted.iter().map(|&(_, p)| p).max();
        let first = newest.and_then(|n| self.submitted.iter().find(|&&(_, p)| p == n)).map(|&(s, _)| s);
        self.submitted.clear();
        if self.keep_back {
            self.back = [self.held, self.back[0]];
        }
        self.held = first;
        first
    }
}

struct Copies {
    ring: Ring,
    textures: Vec<ID3D12Resource>,
    size: (u32, u32),
    format: DXGI_FORMAT,
    /// Per slot: the copy of the title's UI layer taken beside its HUD-less
    /// picture (`crate::framegen::ui_layer_on`), its size and format, and
    /// whether it is of the slot's present copy.
    ui: Vec<Option<UiCopy>>,
}

/// A copy of the title's UI layer, its size and format, and whether it was
/// taken with its slot's present HUD-less copy.
struct UiCopy {
    texture: ID3D12Resource,
    size: (u32, u32),
    format: DXGI_FORMAT,
    fresh: bool,
}

/// The UI layer copy the last present took, with its HUD-less picture
/// ([`presented`]).
static PRESENTED_UI: Mutex<Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>> = Mutex::new(None);

static COPIES: Mutex<Option<Copies>> = Mutex::new(None);

fn copies() -> std::sync::MutexGuard<'static, Option<Copies>> {
    COPIES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The texture the copy recorded on `list` goes to (`size`, `format`; in
/// the common state between uses); `make` makes a new one. None: all are
/// busy, or one could not be made (no copy then).
pub(crate) fn texture_for(
    list: usize,
    size: (u32, u32),
    format: DXGI_FORMAT,
    make: impl FnOnce() -> Option<ID3D12Resource>,
) -> Option<ID3D12Resource> {
    let mut guard = copies();
    if guard.as_ref().is_none_or(|c| (c.size, c.format) != (size, format)) {
        // (Lists and presents hold the old textures they use.)
        let ring = Ring { keep_back: crate::interp::last_hudless_on(), ..Ring::default() };
        *guard = Some(Copies { ring, textures: Vec::new(), size, format, ui: Vec::new() });
    }
    let c = guard.as_mut()?;
    let Some((slot, new)) = c.ring.take(list) else {
        BUSY.fetch_add(1, Relaxed);
        return None;
    };
    if new {
        match make() {
            Some(t) => c.textures.push(t),
            None => {
                c.ring.unmade(list);
                return None;
            }
        }
    }
    // (Its UI layer copy, if any, is of an earlier copy now.)
    if let Some(Some(ui)) = c.ui.get_mut(slot) {
        ui.fresh = false;
    }
    c.textures.get(slot).cloned()
}

/// The texture the UI layer copy recorded on `list` goes to, beside the
/// HUD-less copy [`texture_for`] just gave it a slot for (`size`, `format`
/// of the title's UI texture; in the common state between uses); `make`
/// makes a new one. None: no slot for `list`, or none could be made.
pub(crate) fn ui_texture_for(
    list: usize,
    size: (u32, u32),
    format: DXGI_FORMAT,
    make: impl FnOnce() -> Option<ID3D12Resource>,
) -> Option<ID3D12Resource> {
    let mut guard = copies();
    let c = guard.as_mut()?;
    let slot = c.ring.pending.iter().rev().find(|p| p.0 == list)?.1;
    if c.ui.len() <= slot {
        c.ui.resize_with(slot + 1, || None);
    }
    let entry = &mut c.ui[slot];
    if entry.as_ref().is_none_or(|u| (u.size, u.format) != (size, format)) {
        *entry = Some(UiCopy { texture: make()?, size, format, fresh: false });
    }
    let ui = entry.as_mut()?;
    ui.fresh = true;
    Some(ui.texture.clone())
}

/// The UI layer copy taken with the HUD-less picture the last present took
/// ([`presented`]), its size and format; none if none was taken with it.
pub(crate) fn presented_ui() -> Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)> {
    PRESENTED_UI.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A list with a copy is being submitted (the presenting thread's order).
pub(crate) fn submitted(list: usize) {
    if let Some(c) = copies().as_mut() {
        c.ring.submitted(list, crate::queue::title_presents());
    }
}

/// At a present: the first copy submitted for it, its size and format.
pub(crate) fn presented() -> Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)> {
    let mut guard = copies();
    let c = guard.as_mut()?;
    let slot = c.ring.presented();
    let ui = slot
        .and_then(|s| c.ui.get(s))
        .and_then(Option::as_ref)
        .filter(|u| u.fresh)
        .map(|u| (u.texture.clone(), u.size, u.format));
    *PRESENTED_UI.lock().unwrap_or_else(|e| e.into_inner()) = ui;
    let slot = slot?;
    Some((c.textures.get(slot)?.clone(), c.size, c.format))
}

static PRESENTS: AtomicU64 = AtomicU64::new(0);
static GIVEN: AtomicU64 = AtomicU64::new(0);
static COPIED: AtomicU64 = AtomicU64::new(0);
static TWICE: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

/// A present looked for its HUD-less picture: `copies` lists with a copy
/// were submitted since the one before, and one was `given`. Every five
/// seconds, the HUDLESS line in the recording.
pub(crate) fn counted(copies: u64, given: bool) {
    PRESENTS.fetch_add(1, Relaxed);
    GIVEN.fetch_add(u64::from(given), Relaxed);
    COPIED.fetch_add(copies, Relaxed);
    TWICE.fetch_add(u64::from(copies > 1), Relaxed);
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let Some(at) = *since else {
        *since = Some(now);
        return;
    };
    if now.duration_since(at).as_secs_f32() < 5.0 {
        return;
    }
    *since = Some(now);
    drop(since);
    let [presents, given, copied, twice, busy] =
        [&PRESENTS, &GIVEN, &COPIED, &TWICE, &BUSY].map(|n| n.swap(0, Relaxed));
    crate::overlay::recording_line(&line(presents, given, copied, twice, busy, on()));
}

fn line(presents: u64, given: u64, copied: u64, twice: u64, busy: u64, first: bool) -> String {
    format!(
        "HUDLESS over 5 s ({}): {presents} presents, {given} given a HUD-less picture · copies before the UI composite {copied} ({:.2} a present), presents with two or more {twice} · copies with no texture free {busy}",
        if first { "the first copy a frame, MUD_FRAMEGEN_HUD_FIRST" } else { "the last copy a frame" },
        copied as f64 / presents.max(1) as f64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // As its name says again since the 2026-12-06 evening merge (plan rule
    // 1; Mudskipper(1) had it on when unset).
    #[test]
    fn the_switch_is_off_unless_given() {
        assert!(!switch(Some("0")) && !switch(Some(" off ")) && switch(None));
        assert!(switch(Some("1")) && switch(Some(" on ")));
    }

    /// Two composites a frame, in two lists: the present takes the copy
    /// before the first, and its texture is not written again till the next
    /// present.
    #[test]
    fn the_first_copy_of_a_frame_is_taken() {
        let mut r = Ring::default();
        let (a, new_a) = r.take(1).unwrap();
        let (b, new_b) = r.take(2).unwrap();
        assert!(new_a && new_b && a != b);
        r.submitted(1, 10);
        r.submitted(2, 10);
        assert_eq!(r.presented(), Some(a));
        // The next frame's copies: not into `a`, held; `b` is free again.
        let (c, new_c) = r.take(3).unwrap();
        assert_eq!((c, new_c), (b, false));
        let (d, _) = r.take(4).unwrap();
        assert!(d != a && d != b);
        r.submitted(3, 11);
        r.submitted(4, 11);
        assert_eq!(r.presented(), Some(c));
        // A present without a copy: none, and nothing held.
        assert_eq!(r.presented(), None);
        assert_eq!(r.held, None);
    }

    /// Copies left by a present that took none go to the newest present's
    /// first copy, not the old frame's.
    #[test]
    fn an_older_frames_copy_is_not_taken() {
        let mut r = Ring::default();
        let (old, _) = r.take(1).unwrap();
        r.submitted(1, 5);
        let (new, _) = r.take(2).unwrap();
        r.submitted(2, 6);
        assert!(old != new);
        assert_eq!(r.presented(), Some(new));
    }

    #[test]
    fn no_more_than_the_slots_and_a_list_recorded_again_keeps_one() {
        let mut r = Ring::default();
        for list in 0..SLOTS {
            assert!(r.take(list).is_some());
        }
        assert!(r.take(99).is_none());
        // Recorded again: its old copy goes, its slot with it.
        let (s, new) = r.take(0).unwrap();
        assert!(!new && s < SLOTS);
        assert_eq!(r.pending.iter().filter(|p| p.0 == 0).count(), 1);
        // A new texture that could not be made: as if never taken.
        let mut r = Ring::default();
        assert_eq!(r.take(7), Some((0, true)));
        r.unmade(7);
        assert_eq!((r.made, r.pending.len()), (0, 0));
        assert_eq!(r.take(8), Some((0, true)));
    }

    /// MUD_FG_LAST_HUDLESS: the slots the two presents before the last took
    /// stay untouched (frame generation reads its last frame, and the one
    /// before it, there); the third back is free again. Without it, only the
    /// last present's.
    #[test]
    fn with_the_last_frames_read_where_kept_two_presents_back_are_held() {
        let frame = |r: &mut Ring, list: usize, presents: u64| {
            let (s, _) = r.take(list).unwrap();
            r.submitted(list, presents);
            assert_eq!(r.presented(), Some(s));
            s
        };
        let mut r = Ring { keep_back: true, ..Ring::default() };
        let a = frame(&mut r, 1, 1);
        let b = frame(&mut r, 2, 2);
        let c = frame(&mut r, 3, 3);
        assert!(a != b && b != c && a != c, "each its own slot while held");
        assert_eq!(r.back, [Some(b), Some(a)]);
        let d = frame(&mut r, 4, 4);
        assert!(d != a && d != b && d != c, "three presents' slots held: a fourth");
        // `a` let go now: the next copy takes it.
        assert_eq!(r.take(5), Some((a, false)));
        let mut plain = Ring::default();
        let a = frame(&mut plain, 1, 1);
        let b = frame(&mut plain, 2, 2);
        assert_eq!(plain.take(3), Some((a, false)), "only the last present's held");
        assert!(a != b && plain.back == [None, None]);
    }

    #[test]
    fn never_submitted_copies_are_let_go() {
        let mut r = Ring::default();
        r.take(1).unwrap();
        for i in 0..STALE {
            let list = 100 + i as usize;
            r.take(list).unwrap();
            r.submitted(list, i);
            r.presented();
        }
        assert!(r.pending.iter().all(|p| p.0 != 1));
    }

    #[test]
    fn the_line_says_how_many_copies_a_present() {
        let l = line(150, 148, 300, 150, 0, true);
        assert!(l.contains("150 presents, 148 given") && l.contains("(2.00 a present)") && l.contains("MUD_FRAMEGEN_HUD_FIRST"));
    }
}
