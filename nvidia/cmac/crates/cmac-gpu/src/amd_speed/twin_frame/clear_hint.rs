//! p09-s3 (+ p09-a2 part 1) of the AMD speed plan: the clear value a render or depth target's host
//! copy is made with, `CMAC_AMD_CLEAR_HINT` (off by default; on only on an AMD card, vendor 0x1002,
//! [`super::super::Switch`]).
//!
//! The clear value given at creation is the driver's fast-clear hint: a clear of the whole target
//! with the same format and value is the one the driver may take as a fast clear. A texture the
//! title placed in its memory is made in a heap of the layer's with none at all (`crate::texheap`),
//! and a title texture has the title's, which its clears may not use. With the switch on:
//!
//! - **Learned per texture key** ([`Key`]: host format, target or depth, width, height, slices,
//!   samples): each whole clear of a target (`crate::list`'s `clear_rtv` / `clear_dsv`, through
//!   [`super::census::clear_colour`] / [`super::census::clear_depth`]) teaches its key the view's
//!   typed format and value. After [`LEARN_AFTER`] clears that agree, and none that disagrees (a key
//!   cleared to two values is mixed, never hinted), a target of that key made later without a clear
//!   value is given the learned one ("set"), and one given another value has the learned one in its
//!   place ("replaced").
//! - **Typed clear format for typeless depth** (p09-a2 part 1): a depth target whose given clear
//!   value names a format of a depth family that is no depth format (the typeless one, or the
//!   shaders' read format) gets the family's depth format ([`typed_depth`]), as a depth clear value
//!   must name.
//! - A learned format is only given where the host takes it: the texture's own, or a typed one of a
//!   typeless texture's family ([`allowed`]); else it is counted as refused.
//!
//! A clear value at creation only hints: it changes no texel, no command and no view, and the first
//! use of a placed target is still the title's clear (picture identical; the flight's picdiff checks
//! it). Counted ([`window`]): the line `clear hints: set N, matched M, fast clears F ...` and the
//! black box's [`HINT_EVENT`] every 5 s window with anything to say.
//!
//! Off (unset, or any other card, NVIDIA's included) [`at_creation`] gives back what it was given,
//! and the clear and made entries return at their first load: no lock, no map, nothing recorded.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_CLEAR_HINT";

static HINT: super::super::Switch = super::super::Switch::new(SWITCH);

/// The black box's `amd.clear_hint` (923, the lane's overflow), one a 5 s window with anything
/// counted: `aux` 0; words: pack16(targets set, replaced, typed depth formats, refused for their
/// format); pack32(clears of hinted targets, of them matching); pack32(fast clears, keys learned);
/// pack32(keys mixed, the window's frames).
pub(crate) const HINT_EVENT: u16 = 923;

/// Whole clears that agree before a key's value is given.
pub(crate) const LEARN_AFTER: u32 = 2;

/// Keys remembered; more are not learned.
pub(crate) const MOST_KEYS: usize = 4096;

/// Hinted targets remembered (for their clears' count); more are not counted.
pub(crate) const MOST_HINTED: usize = 1 << 16;

const RENDER_TARGET: u32 = 1;
const DEPTH_STENCIL: u32 = 2;

/// Whether the switch is on (asked and an AMD card). One atomic load once the host device is made.
#[inline]
pub(crate) fn on() -> bool {
    HINT.on()
}

/// A target's key: what its host copy is made as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    /// The host format (a typeless one for a depth texture shaders read).
    pub format: u32,
    /// Render target (1) or depth (2), the resource flags' two bits.
    pub kind: u32,
    pub width: u64,
    pub height: u32,
    pub slices: u16,
    pub samples: u32,
}

impl Key {
    /// The key of a host texture as made (`crate::resource`'s host description) or as its
    /// `GetDesc` says: `None` for one that is no target.
    pub(crate) const fn of(
        format: u32,
        flags: u32,
        width: u64,
        height: u32,
        slices: u16,
        samples: u32,
    ) -> Option<Self> {
        let kind = flags & (RENDER_TARGET | DEPTH_STENCIL);
        if kind == 0 {
            return None;
        }
        Some(Key {
            format,
            kind,
            width,
            height,
            slices,
            samples,
        })
    }

    const fn depth(&self) -> bool {
        self.kind & DEPTH_STENCIL != 0
    }
}

/// The depth format of a depth family (`crate::resource::DEPTH_FORMATS`) for `format`, a format of
/// that family; `None` for a format of no depth family. Pure.
pub(crate) fn typed_depth(format: u32) -> Option<u32> {
    let family = crate::resource::family(format);
    crate::resource::DEPTH_FORMATS
        .iter()
        .find(|&&(_, typeless)| typeless == family)
        .map(|&(typed, _)| typed)
}

/// Whether a clear value of `value_format` may go with a texture of `texture_format`: the same,
/// or a typed format of a typeless texture's family. Pure.
pub(crate) fn allowed(value_format: u32, texture_format: u32) -> bool {
    if super::census::typeless(value_format) {
        return false;
    }
    value_format == texture_format
        || (super::census::typeless(texture_format)
            && crate::resource::family(value_format) == texture_format)
}

/// What a key has learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Learned {
    /// A clear value (format, then colour or depth and stencil) and the whole clears that agreed;
    /// for depth, whether a clear said the stencil.
    Value {
        value: [u32; 5],
        agreed: u32,
        stencil: bool,
    },
    /// Cleared to more than one value: never hinted.
    Mixed,
}

/// A whole clear as the title asks it, in clear value words: format, then colour, or depth bits
/// and stencil; for depth the flags (1 depth, 2 stencil).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cleared {
    pub value: [u32; 5],
    pub depth_flags: u32,
}

/// Whether a clear agrees with a value (for depth only what it clears). Pure.
pub(crate) fn agrees(value: &[u32; 5], c: &Cleared, depth: bool) -> bool {
    if value[0] != c.value[0] {
        return false;
    }
    if !depth {
        return value[1..] == c.value[1..];
    }
    (c.depth_flags & 1 == 0 || value[1] == c.value[1])
        && (c.depth_flags & 2 == 0 || value[2] & 0xFF == c.value[2] & 0xFF)
}

/// A key's learning from one whole clear. Pure.
pub(crate) fn learn(was: Option<Learned>, c: &Cleared, depth: bool) -> Learned {
    // (A depth clear that leaves the depth teaches no value.)
    if depth && c.depth_flags & 1 == 0 {
        return was.unwrap_or(Learned::Value {
            value: c.value,
            agreed: 0,
            stencil: false,
        });
    }
    match was {
        None => Learned::Value {
            value: c.value,
            agreed: 1,
            stencil: !depth || c.depth_flags & 2 != 0,
        },
        Some(Learned::Mixed) => Learned::Mixed,
        Some(Learned::Value {
            mut value,
            agreed,
            stencil,
        }) => {
            if agreed == 0 {
                return Learned::Value {
                    value: c.value,
                    agreed: 1,
                    stencil: !depth || c.depth_flags & 2 != 0,
                };
            }
            // (A stencil not said before is taken from the first clear that says it.)
            let check = Cleared {
                depth_flags: if stencil {
                    c.depth_flags
                } else {
                    c.depth_flags & 1
                },
                ..*c
            };
            if !agrees(&value, &check, depth) {
                return Learned::Mixed;
            }
            let stencil = stencil || (depth && c.depth_flags & 2 != 0);
            if depth && c.depth_flags & 2 != 0 {
                value[2] = c.value[2] & 0xFF;
            }
            Learned::Value {
                value,
                agreed: agreed.saturating_add(1),
                stencil,
            }
        }
    }
}

/// The value a key gives, once learned well enough.
pub(crate) fn ripe(l: Option<&Learned>) -> Option<[u32; 5]> {
    match l {
        Some(&Learned::Value { value, agreed, .. }) if agreed >= LEARN_AFTER => Some(value),
        _ => None,
    }
}

/// What [`decide`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Decided {
    pub set: bool,
    pub replaced: bool,
    pub typed: bool,
    pub refused: bool,
}

/// The clear value a target of `key` is made with: `given` (format first) with a depth format typed
/// (p09-a2 part 1), then the key's learned value where there is one the host takes (`learned`).
/// `on` false: `given`, untouched, whatever else. Pure.
pub(crate) fn decide(
    on: bool,
    key: Option<Key>,
    given: Option<[u32; 5]>,
    learned: Option<[u32; 5]>,
) -> (Option<[u32; 5]>, Decided) {
    let mut d = Decided::default();
    let Some(key) = key.filter(|_| on) else {
        return (given, d);
    };
    let mut value = given;
    if key.depth()
        && let Some(v) = value.as_mut()
        && let Some(typed) = typed_depth(v[0])
        && typed != v[0]
    {
        v[0] = typed;
        d.typed = true;
    }
    if let Some(l) = learned {
        if !allowed(l[0], key.format) {
            d.refused = true;
        } else {
            match value {
                None => {
                    value = Some(l);
                    d.set = true;
                }
                Some(v) if v != l => {
                    value = Some(l);
                    d.replaced = true;
                }
                Some(_) => {}
            }
        }
    }
    (value, d)
}

#[derive(Default)]
struct Table {
    keys: HashMap<Key, Learned>,
    /// Hinted targets (their host texture's pointer): the value and whether depth.
    hinted: HashMap<usize, ([u32; 5], bool)>,
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    let mut g = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Table::default))
}

static SET: AtomicU64 = AtomicU64::new(0);
static REPLACED: AtomicU64 = AtomicU64::new(0);
static TYPED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static CLEARS: AtomicU64 = AtomicU64::new(0);
static MATCHED: AtomicU64 = AtomicU64::new(0);
static FAST: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The value [`at_creation`] hinted, for the [`made`] that follows it on this thread.
    static PENDING: Cell<Option<[u32; 5]>> = const { Cell::new(None) };
}

/// `crate::resource`'s `host_texture`, before it makes a host texture (hook request in
/// `exec/hooks/twin-frame.md`): the clear value to make it with, `given` the title's (format first,
/// `None` for none). Off, and for a texture that is no target: `given` as it is, after one load.
#[allow(clippy::too_many_arguments)] // (the host description's own fields)
#[allow(dead_code)] // (called once the registry applies this lane's hook)
pub(crate) fn at_creation(
    given: Option<[u32; 5]>,
    format: u32,
    flags: u32,
    width: u64,
    height: u32,
    slices: u16,
    samples: u32,
) -> Option<[u32; 5]> {
    if !on() {
        return given;
    }
    let key = Key::of(format, flags, width, height, slices, samples);
    PENDING.set(None);
    let Some(k) = key else { return given };
    let learned = with(|t| ripe(t.keys.get(&k)));
    let (value, d) = decide(true, key, given, learned);
    for (yes, n) in [
        (d.set, &SET),
        (d.replaced, &REPLACED),
        (d.typed, &TYPED),
        (d.refused, &REFUSED),
    ] {
        if yes {
            n.fetch_add(1, Relaxed);
        }
    }
    if d.set || d.replaced {
        PENDING.set(value);
    }
    value
}

/// The host texture `texture` (its pointer) just made after [`at_creation`], a target (`flags`):
/// remembered as hinted if it was, forgotten if not (a pointer used again). Off: one load.
pub(crate) fn made(texture: usize, flags: u32) {
    if !on() || flags & (RENDER_TARGET | DEPTH_STENCIL) == 0 {
        return;
    }
    let pending = PENDING.take();
    let depth = flags & DEPTH_STENCIL != 0;
    with(|t| match pending {
        Some(v) if t.hinted.len() < MOST_HINTED || t.hinted.contains_key(&texture) => {
            t.hinted.insert(texture, (v, depth));
        }
        _ => {
            t.hinted.remove(&texture);
        }
    });
}

fn note_clear(t: &mut Table, texture: usize, key: Key, c: &Cleared, whole: bool) -> (bool, bool) {
    if whole && (t.keys.len() < MOST_KEYS || t.keys.contains_key(&key)) {
        let l = learn(t.keys.get(&key).copied(), c, key.depth());
        t.keys.insert(key, l);
    }
    match t.hinted.get(&texture) {
        Some((v, depth)) => (true, agrees(v, c, *depth)),
        None => (false, false),
    }
}

/// A clear of host texture `texture` (`crate::list`, through the census's clear entries): its
/// description, the view's typed format (0: the texture's), the value in clear value words, the
/// depth flags, rectangles or whole. Off: one load.
pub(crate) fn cleared(
    texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    desc: &windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC,
    mut c: Cleared,
    rects: bool,
) {
    if !on() {
        return;
    }
    let Some(key) = Key::of(
        desc.Format.0 as u32,
        desc.Flags.0 as u32,
        desc.Width,
        desc.Height,
        desc.DepthOrArraySize,
        desc.SampleDesc.Count,
    ) else {
        return;
    };
    if c.value[0] == 0 {
        c.value[0] = key.format;
    }
    let raw = windows::core::Interface::as_raw(texture) as usize;
    let (hinted, matched) = with(|t| note_clear(t, raw, key, &c, !rects));
    if hinted {
        CLEARS.fetch_add(1, Relaxed);
        if matched {
            MATCHED.fetch_add(1, Relaxed);
            if !rects {
                FAST.fetch_add(1, Relaxed);
            }
        }
    }
}

/// A title present (the lane's frame entry, `super::rt_post_frame`). Off: one load.
#[inline]
pub(crate) fn frame() {
    if on() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// The window's counts, taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub set: u64,
    pub replaced: u64,
    pub typed: u64,
    pub refused: u64,
    pub clears: u64,
    pub matched: u64,
    pub fast: u64,
    pub learned: u64,
    pub mixed: u64,
    pub frames: u64,
}

impl Counts {
    const fn any(&self) -> bool {
        self.set + self.replaced + self.typed + self.refused + self.clears > 0
    }
}

/// The line.
pub(crate) fn line(c: &Counts) -> String {
    let f = c.frames.max(1) as f64;
    format!(
        "clear hints: set {}, matched {}, fast clears {} (p09-s3 + p09-a2 part 1, CMAC_AMD_CLEAR_HINT) over {} frames; \
         targets made with the learned value in place of the title's {}, depth clear formats typed {}, learned values \
         the host would not take {}; clears of hinted targets {} ({:.2} a frame), of them matching {} and whole {} (the \
         driver's fast-clear hint met; whether the card fast-cleared is not seen); keys learned {}, mixed {}",
        c.set,
        c.matched,
        c.fast,
        c.frames,
        c.replaced,
        c.typed,
        c.refused,
        c.clears,
        c.clears as f64 / f,
        c.matched,
        c.fast,
        c.learned,
        c.mixed
    )
}

/// The event's words.
pub(crate) fn words(c: &Counts) -> [u64; 4] {
    use crate::cutdiag::{pack16, pack32};
    [
        pack16([c.set, c.replaced, c.typed, c.refused]),
        pack32(c.clears, c.matched),
        pack32(c.fast, c.learned),
        pack32(c.mixed, c.frames),
    ]
}

/// The lane's every-second report (`super::rt_post_window`): every 5 s with anything counted, the
/// line and the event. Off: one load.
pub(crate) fn window() {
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
    let (learned, mixed) = with(|t| {
        let mixed = t
            .keys
            .values()
            .filter(|l| matches!(l, Learned::Mixed))
            .count() as u64;
        let learned = t.keys.values().filter(|l| ripe(Some(l)).is_some()).count() as u64;
        (learned, mixed)
    });
    let c = Counts {
        set: SET.swap(0, Relaxed),
        replaced: REPLACED.swap(0, Relaxed),
        typed: TYPED.swap(0, Relaxed),
        refused: REFUSED.swap(0, Relaxed),
        clears: CLEARS.swap(0, Relaxed),
        matched: MATCHED.swap(0, Relaxed),
        fast: FAST.swap(0, Relaxed),
        learned,
        mixed,
        frames: FRAMES.swap(0, Relaxed),
    };
    if !c.any() {
        return;
    }
    crate::overlay::record::logged("CLEARHINT", line(&c));
    if mudskipper_blackbox::running() {
        super::super::event(HINT_EVENT, 0, words(&c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: u32 = 0x3F80_0000;

    fn depth_key() -> Key {
        Key::of(39, DEPTH_STENCIL, 3840, 2160, 1, 1).unwrap()
    }

    fn colour_key() -> Key {
        Key::of(10, RENDER_TARGET, 1920, 1080, 1, 1).unwrap()
    }

    #[test]
    fn off_or_another_card_the_clear_value_is_the_titles() {
        // (CMAC_AMD_CLEAR_HINT is never set in the tests: off on either card, and on another card
        // off whatever it is.)
        let given = Some([40, ONE, 0, 0, 0]);
        let learned = Some([40, 0, 0, 0, 0]);
        for k in [Some(depth_key()), Some(colour_key()), None] {
            for g in [None, given, Some([39, ONE, 0, 0, 0])] {
                assert_eq!(decide(false, k, g, learned), (g, Decided::default()));
            }
        }
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!on());
                for g in [None, given, Some([39, ONE, 0, 0, 0])] {
                    assert_eq!(at_creation(g, 39, DEPTH_STENCIL, 3840, 2160, 1, 1), g);
                    assert_eq!(at_creation(g, 10, RENDER_TARGET, 1920, 1080, 1, 1), g);
                }
                made(0x1000, DEPTH_STENCIL);
                frame();
                window();
            });
        }
        for n in [
            &SET, &REPLACED, &TYPED, &REFUSED, &CLEARS, &MATCHED, &FAST, &FRAMES,
        ] {
            assert_eq!(n.load(Relaxed), 0);
        }
        let g = TABLE.lock().unwrap();
        assert!(
            g.as_ref()
                .is_none_or(|t| t.keys.is_empty() && t.hinted.is_empty())
        );
    }

    #[test]
    fn a_key_learns_after_clears_that_agree() {
        let d = Cleared {
            value: [40, ONE, 0, 0, 0],
            depth_flags: 1,
        };
        let one = learn(None, &d, true);
        assert_eq!(ripe(Some(&one)), None);
        let two = learn(Some(one), &d, true);
        assert_eq!(ripe(Some(&two)), Some([40, ONE, 0, 0, 0]));
        // (Another depth: mixed for good.)
        let other = Cleared {
            value: [40, 0, 0, 0, 0],
            depth_flags: 1,
        };
        let mixed = learn(Some(two), &other, true);
        assert_eq!(mixed, Learned::Mixed);
        assert_eq!(learn(Some(mixed), &d, true), Learned::Mixed);
        assert_eq!(ripe(Some(&Learned::Mixed)), None);
        // (A stencil said later is taken; then it must agree.)
        let ds = Cleared {
            value: [40, ONE, 7, 0, 0],
            depth_flags: 3,
        };
        let s = learn(Some(two), &ds, true);
        assert_eq!(ripe(Some(&s)), Some([40, ONE, 7, 0, 0]));
        let ds8 = Cleared {
            value: [40, ONE, 8, 0, 0],
            depth_flags: 3,
        };
        assert_eq!(learn(Some(s), &ds8, true), Learned::Mixed);
        // (A stencil-only clear teaches nothing.)
        let st = Cleared {
            value: [40, 0, 9, 0, 0],
            depth_flags: 2,
        };
        assert_eq!(learn(Some(two), &st, true), two);
        // Colour: every channel.
        let c = Cleared {
            value: [10, 0, 0, 0, ONE],
            depth_flags: 0,
        };
        let c2 = learn(Some(learn(None, &c, false)), &c, false);
        assert_eq!(ripe(Some(&c2)), Some([10, 0, 0, 0, ONE]));
        let c3 = Cleared {
            value: [10, 0, 0, ONE, ONE],
            depth_flags: 0,
        };
        assert_eq!(learn(Some(c2), &c3, false), Learned::Mixed);
        // Another format: disagrees.
        let c4 = Cleared {
            value: [2, 0, 0, 0, ONE],
            depth_flags: 0,
        };
        assert_eq!(learn(Some(c2), &c4, false), Learned::Mixed);
    }

    #[test]
    fn on_the_learned_value_is_given_where_the_host_takes_it() {
        let learned = Some([40, ONE, 0, 0, 0]);
        let (v, d) = decide(true, Some(depth_key()), None, learned);
        assert_eq!(v, learned);
        assert_eq!(
            d,
            Decided {
                set: true,
                ..Decided::default()
            }
        );
        let (v, d) = decide(true, Some(depth_key()), Some([40, 0, 0, 0, 0]), learned);
        assert_eq!(v, learned);
        assert!(d.replaced && !d.set);
        let (v, d) = decide(true, Some(depth_key()), learned, learned);
        assert_eq!((v, d), (learned, Decided::default()));
        // A format the host would not take with the texture: refused, the title's kept.
        let (v, d) = decide(true, Some(colour_key()), None, Some([28, 0, 0, 0, 0]));
        assert_eq!(v, None);
        assert!(d.refused);
        // Nothing learned: the title's.
        assert_eq!(
            decide(true, Some(colour_key()), None, None),
            (None, Decided::default())
        );
        // No target: the title's.
        assert_eq!(
            decide(true, None, None, learned),
            (None, Decided::default())
        );
    }

    #[test]
    fn a_depth_clear_value_names_the_depth_format() {
        // R32 family: typeless 39, read format 41 -> D32_FLOAT 40.
        assert_eq!(typed_depth(39), Some(40));
        assert_eq!(typed_depth(41), Some(40));
        assert_eq!(typed_depth(40), Some(40));
        // R24G8 family -> D24S8 45; R16 family -> D16 55; R32G8X24 -> D32S8X24 20.
        assert_eq!(typed_depth(44), Some(45));
        assert_eq!(typed_depth(53), Some(55));
        assert_eq!(typed_depth(19), Some(20));
        assert_eq!(typed_depth(10), None);
        let (v, d) = decide(true, Some(depth_key()), Some([39, ONE, 0, 0, 0]), None);
        assert_eq!(v, Some([40, ONE, 0, 0, 0]));
        assert!(d.typed);
        let (v, d) = decide(true, Some(depth_key()), Some([40, ONE, 0, 0, 0]), None);
        assert_eq!(v, Some([40, ONE, 0, 0, 0]));
        assert!(!d.typed);
        // A colour target's value is not touched.
        let c = Key::of(39, RENDER_TARGET, 64, 64, 1, 1);
        assert_eq!(
            decide(true, c, Some([41, 0, 0, 0, 0]), None).0,
            Some([41, 0, 0, 0, 0])
        );
    }

    #[test]
    fn allowed_formats() {
        assert!(allowed(40, 39));
        assert!(allowed(40, 40));
        assert!(!allowed(39, 39));
        assert!(!allowed(41, 40));
        assert!(allowed(28, 27));
        assert!(allowed(29, 27));
        assert!(!allowed(28, 10));
    }

    #[test]
    fn the_table_counts_hinted_clears() {
        let mut t = Table::default();
        let k = depth_key();
        let d = Cleared {
            value: [40, ONE, 0, 0, 0],
            depth_flags: 1,
        };
        assert_eq!(note_clear(&mut t, 1, k, &d, true), (false, false));
        assert_eq!(note_clear(&mut t, 1, k, &d, false), (false, false));
        // (A clear of rectangles teaches nothing.)
        assert_eq!(ripe(t.keys.get(&k)), None);
        assert_eq!(note_clear(&mut t, 1, k, &d, true), (false, false));
        assert_eq!(ripe(t.keys.get(&k)), Some([40, ONE, 0, 0, 0]));
        t.hinted.insert(2, ([40, ONE, 0, 0, 0], true));
        assert_eq!(note_clear(&mut t, 2, k, &d, true), (true, true));
        let other = Cleared {
            value: [40, 0, 0, 0, 0],
            depth_flags: 1,
        };
        assert_eq!(note_clear(&mut t, 2, k, &other, true), (true, false));
        assert_eq!(t.keys.get(&k), Some(&Learned::Mixed));
    }

    #[test]
    fn the_line_and_words() {
        let c = Counts {
            set: 3,
            replaced: 1,
            typed: 2,
            refused: 0,
            clears: 40,
            matched: 38,
            fast: 36,
            learned: 5,
            mixed: 1,
            frames: 20,
        };
        let l = line(&c);
        assert!(l.starts_with("clear hints: set 3, matched 38, fast clears 36 (p09-s3 + p09-a2 part 1, CMAC_AMD_CLEAR_HINT) over 20 frames;"), "{l}");
        assert!(
            l.contains("clears of hinted targets 40 (2.00 a frame)"),
            "{l}"
        );
        let w = words(&c);
        assert_eq!(w[0], crate::cutdiag::pack16([3, 1, 2, 0]));
        assert_eq!(w[1], 40 << 32 | 38);
        assert_eq!(w[3], 1 << 32 | 20);
        assert!(crate::amd_speed::plan_code(HINT_EVENT));
        assert!(!Counts::default().any());
    }
}
