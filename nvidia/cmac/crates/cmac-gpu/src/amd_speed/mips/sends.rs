//! **p15-a1 (2026-12-26): the mip handles' lists and the CPU's detiles, counted.**
//!
//! `Host::mips_send` makes one list a submission for the mip handles' queued ops
//! (`crate::mips::Op`): uploads of CPU-detiled levels, pieces detiled on the card, card copies of
//! kept levels and the `Shows` exchanges. A long list stretches the frame it lands in (the
//! "mip-copy stretch" of the plan, 9-10 ms on a few frames of the full track [measured, 12-26]),
//! and nothing said which list, how large, or in which frame. With `CMAC_AMD_W0_COUNTERS` on an
//! AMD card this counts:
//! - every list: its ops by kind, its bytes, the CPU time from taking the ops to sending the list;
//! - each long list ([`long`]) as its own black-box event with its anchor: the QPC count when it
//!   was sent (the clock PresentMon's frames are on; its rate is the meta
//!   `speed.mips_send.qpc_hz`), the engine's frame (`crate::frame::current`) and the submission;
//! - why each piece of a read went to the CPU's detile and not the card's ([`Why`]), with the
//!   bytes and the CPU time of those detiles, and the pieces that went to the card.
//!
//! Said once a minute as fields of the session watch's flicker line (after the kept-drop fields)
//! and as events 821-824; 820 is per long list (at most [`MOST_LONG`] a minute). Off (the switch
//! unset, or any card not AMD's) nothing is counted, no clock is read, no lock is taken and
//! nothing is recorded or said. Nothing here changes a list, a detile or a picture.

use std::sync::Mutex;
use std::time::Instant;

use super::super::w0;

/// `amd.w0.mips_list_long`: one long list ([`long`]). Words: the QPC count when it was sent,
/// `pack_u32x2(engine frame, submission)`, `pack_u32x2(ops, CPU µs)`, its bytes. aux: the ops
/// left out (no texture), 15 bits saturating.
pub const EV_LIST_LONG: u16 = 820;
/// `amd.w0.mips_lists`: the minute's lists. Words: lists, `pack_u32x2(ops, most ops in a list)`,
/// bytes, `pack_u32x2(CPU µs, most CPU µs in a list)`. aux: the long lists (15 bits saturating).
pub const EV_LISTS: u16 = 821;
/// `amd.w0.mips_list_kinds`: the minute's ops by kind. Words: upload copies (CPU-detiled
/// subresources), card-detiled pieces, kept-level copies (subresources), `Shows`. aux: ops left out.
pub const EV_LIST_KINDS: u16 = 822;
/// `amd.w0.cpu_detile_why`: the minute's pieces detiled by the CPU, by [`Why`]. Words:
/// `pack_u32x2` of the reasons two by two in [`Why::ALL`] order (kept check, CPU image; title
/// reads, shape; out of the read, GPU detile off; format, no pass). aux: declined (15 bits).
pub const EV_CPU_DETILE_WHY: u16 = 823;
/// `amd.w0.cpu_detile`: words: the minute's CPU-detiled bytes, CPU detile µs, pieces prepared for
/// the card, their bytes. aux 0.
pub const EV_CPU_DETILE: u16 = 824;

/// A list is long from this many ops [estimate: the full track's 9-10 ms lists are thousands of
/// ops; an ordinary one tens].
const LONG_OPS: u64 = 256;
/// ... or this many bytes.
const LONG_BYTES: u64 = 16 << 20;
/// ... or this much CPU time, µs.
const LONG_US: u64 = 2_000;
/// The most long-list events a minute; the rest are counted, not recorded.
pub const MOST_LONG: u64 = 120;

/// Why a piece of a read was detiled by the CPU (`crate::mips::detile`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// The kept store's check hashes the pieces (`kept_check`).
    Hashes,
    /// The title reads level 0 on its CPU: its image is made from the same detile.
    CpuImage,
    /// The title reads the texture on its CPU (the read asked for no card detile).
    TitleReads,
    /// The footprint's rows are not the level's (padding, depth).
    Shape,
    /// The piece is not wholly inside the bytes read.
    Range,
    /// `CMAC_GPU_DETILE` is off.
    Off,
    /// The card's pass does not take the format or layout (`crate::detile_gpu::supports`).
    Format,
    /// The card's pass could not be made.
    NoPass,
    /// Declined by the preparation (scratch room, upload memory, bounds: the detile line's
    /// reasons).
    Declined,
}

impl Why {
    #[cfg(test)]
    pub const ALL: [Why; 9] =
        [Why::Hashes, Why::CpuImage, Why::TitleReads, Why::Shape, Why::Range, Why::Off, Why::Format, Why::NoPass, Why::Declined];

    const NAMES: [&'static str; 9] = [
        "kept check hashes",
        "CPU image of level 0",
        "title reads it",
        "rows not the level's",
        "not inside the read",
        "CMAC_GPU_DETILE off",
        "format the card pass does not take",
        "no card pass",
        "declined (see the detile line)",
    ];

    /// The reason of a read that asked for no card detile (`!gpu || cpu || hashes`).
    pub(crate) fn not_asked(hashes: bool, cpu: bool) -> Why {
        if hashes {
            Why::Hashes
        } else if cpu {
            Why::CpuImage
        } else {
            Why::TitleReads
        }
    }

    /// A declined preparation, told apart by the pass's own checks (`crate::detile_gpu`).
    fn refined(self, off: bool, supported: bool, pass: bool) -> Why {
        match self {
            Why::Declined if off => Why::Off,
            Why::Declined if !supported => Why::Format,
            Why::Declined if !pass => Why::NoPass,
            other => other,
        }
    }
}

/// An op's kind in a list, as [`List`] counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Upload,
    Card,
    Copy,
    Shows,
}

/// One list's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct List {
    ops: u64,
    left_out: u64,
    uploads: u64,
    upload_bytes: u64,
    card: u64,
    card_bytes: u64,
    copies: u64,
    shows: u64,
    us: u64,
}

impl List {
    fn add(&mut self, kind: Kind, pieces: u64, bytes: u64) {
        self.ops += 1;
        match kind {
            Kind::Upload => (self.uploads += pieces, self.upload_bytes += bytes),
            Kind::Card => (self.card += pieces, self.card_bytes += bytes),
            Kind::Copy => (self.copies += pieces, ()),
            Kind::Shows => (self.shows += 1, ()),
        };
    }

    fn bytes(&self) -> u64 {
        self.upload_bytes + self.card_bytes
    }

    fn long(&self) -> bool {
        long(self.ops, self.bytes(), self.us)
    }
}

/// Whether a list of `ops`, `bytes` and `us` of CPU time is long (its own event).
pub fn long(ops: u64, bytes: u64, us: u64) -> bool {
    ops >= LONG_OPS || bytes >= LONG_BYTES || us >= LONG_US
}

/// Where a list was sent: the QPC count, the engine's frame, the submission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Anchor {
    qpc: u64,
    frame: u64,
    submission: u64,
}

/// A minute's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Window {
    lists: u64,
    sum: List,
    most_ops: u64,
    most_us: u64,
    /// The list of the most CPU time, with its anchor.
    slowest: Option<(List, Anchor)>,
    long: u64,
    long_recorded: u64,
    why: [u64; 9],
    cpu_bytes: u64,
    cpu_us: u64,
    to_card: u64,
    to_card_bytes: u64,
}

impl Window {
    /// Counts list `l` sent at `at`; whether its own event is to be recorded.
    fn list(&mut self, l: List, at: Anchor) -> bool {
        self.lists += 1;
        let s = &mut self.sum;
        s.ops += l.ops;
        s.left_out += l.left_out;
        s.uploads += l.uploads;
        s.upload_bytes += l.upload_bytes;
        s.card += l.card;
        s.card_bytes += l.card_bytes;
        s.copies += l.copies;
        s.shows += l.shows;
        s.us += l.us;
        self.most_ops = self.most_ops.max(l.ops);
        if self.slowest.is_none_or(|(s, _)| l.us > s.us) {
            self.slowest = Some((l, at));
        }
        self.most_us = self.most_us.max(l.us);
        if !l.long() {
            return false;
        }
        self.long += 1;
        if self.long_recorded >= MOST_LONG {
            return false;
        }
        self.long_recorded += 1;
        true
    }

    fn fields(&self) -> String {
        let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
        let s = &self.sum;
        let slowest = match self.slowest {
            Some((l, a)) => format!(
                " (slowest {} µs, {} ops, {:.1} MB, at frame {}, submission {}, qpc {})",
                l.us,
                l.ops,
                mb(l.bytes()),
                a.frame,
                a.submission,
                a.qpc
            ),
            None => String::new(),
        };
        let why: Vec<String> = Why::NAMES.iter().zip(self.why).map(|(name, n)| format!("{name} {n}")).collect();
        format!(
            "; mip handles' lists this minute ({}): {} lists, {} ops (most {}), {:.1} MB; uploads {} pieces {:.1} MB, \
             card detiles {} pieces {:.1} MB, kept-level copies {}, shows {}, left out {}; CPU {:.2} ms{}; long lists {} \
             (recorded {}); CPU detiles by reason: {}; {:.1} MB in {:.2} ms; card detiles prepared {}, {:.1} MB",
            w0::SWITCH,
            self.lists,
            s.ops,
            self.most_ops,
            mb(s.bytes()),
            s.uploads,
            mb(s.upload_bytes),
            s.card,
            mb(s.card_bytes),
            s.copies,
            s.shows,
            s.left_out,
            s.us as f64 / 1000.0,
            slowest,
            self.long,
            self.long_recorded,
            why.join(", "),
            mb(self.cpu_bytes),
            self.cpu_us as f64 / 1000.0,
            self.to_card,
            mb(self.to_card_bytes),
        )
    }

    fn events(&self) -> [(u16, u16, [u64; 4]); 4] {
        use mudskipper_blackbox::payload::pack_u32x2 as two;
        let s = &self.sum;
        let w = &self.why;
        let aux = |n: u64| n.min(0x7fff) as u16;
        [
            (EV_LISTS, aux(self.long), [self.lists, two(s.ops, self.most_ops), s.bytes(), two(s.us, self.most_us)]),
            (EV_LIST_KINDS, aux(s.left_out), [s.uploads, s.card, s.copies, s.shows]),
            (EV_CPU_DETILE_WHY, aux(w[8]), [two(w[0], w[1]), two(w[2], w[3]), two(w[4], w[5]), two(w[6], w[7])]),
            (EV_CPU_DETILE, 0, [self.cpu_bytes, self.cpu_us, self.to_card, self.to_card_bytes]),
        ]
    }
}

/// The long list's event words.
fn long_event(l: &List, a: &Anchor) -> (u16, u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2 as two;
    (EV_LIST_LONG, l.left_out.min(0x7fff) as u16, [a.qpc, two(a.frame, a.submission), two(l.ops, l.us), l.bytes()])
}

static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Window) -> R) -> R {
    let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    f(w.get_or_insert_with(Window::default))
}

fn qpc() -> u64 {
    let mut count = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut count) };
    count as u64
}

fn qpc_hz() -> u64 {
    let mut hz = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut hz) };
    hz as u64
}

/// Whether DXGI format `f` is block compressed (BC1-BC5: 70-84, BC6H-BC7: 94-99).
const fn block_compressed(f: i32) -> bool {
    matches!(f, 70..=84 | 94..=99)
}

/// The bytes of a placed footprint (block-compressed rows are four texel rows).
pub(super) fn footprint_bytes(f: &windows::Win32::Graphics::Direct3D12::D3D12_PLACED_SUBRESOURCE_FOOTPRINT) -> u64 {
    let rows = if block_compressed(f.Footprint.Format.0) {
        f.Footprint.Height.div_ceil(4)
    } else {
        f.Footprint.Height
    };
    u64::from(f.Footprint.RowPitch) * u64::from(rows) * u64::from(f.Footprint.Depth)
}

/// `Host::mips_send`, once its ops are taken: the clock for the list's CPU time, read only while
/// the counters are on (`None` off).
#[inline]
pub(crate) fn list_began() -> Option<Instant> {
    w0::on().then(Instant::now)
}

/// `Host::mips_send`, once its list is sent for submission `number`: counts the list of `ops`
/// (`resolved` of them found their textures) begun at `began` ([`list_began`]). `None`: nothing.
pub(crate) fn list_sent(number: u64, began: Option<Instant>, ops: &[crate::mips::Op], resolved: usize) {
    let Some(began) = began else { return };
    use crate::mips::Op;
    let mut l = List::default();
    for op in ops {
        match op {
            Op::Upload { copies, .. } => {
                l.add(Kind::Upload, copies.len() as u64, copies.iter().map(|(_, f)| footprint_bytes(f)).sum())
            }
            Op::GpuUpload { prepared, .. } => l.add(Kind::Card, 1, footprint_bytes(&prepared.footprint)),
            Op::Copy { subresources, .. } => l.add(Kind::Copy, subresources.len() as u64, 0),
            Op::Shows { .. } => l.add(Kind::Shows, 1, 0),
        }
    }
    let shows = l.shows as usize;
    l.left_out = ops.len().saturating_sub(resolved + shows) as u64;
    l.us = began.elapsed().as_micros() as u64;
    let at = Anchor { qpc: qpc(), frame: crate::frame::current(), submission: number };
    static HZ: std::sync::Once = std::sync::Once::new();
    HZ.call_once(|| mudskipper_blackbox::set_meta("speed.mips_send.qpc_hz", &qpc_hz().to_string()));
    if with(|w| w.list(l, at)) {
        let (code, aux, p) = long_event(&l, &at);
        super::super::event(code, aux, p);
    }
}

/// `crate::mips::detile`: a piece of `bytes` went to the CPU's detile for `why`; a declined one
/// is told apart by `declined` ([`declined`]), called only then. `on`: the caller's reading of
/// [`w0::on`].
#[inline]
pub(crate) fn to_cpu(on: bool, why: Why, bytes: u64, declined: impl FnOnce() -> Why) {
    if !on {
        return;
    }
    let why = if why == Why::Declined { declined() } else { why };
    with(|w| {
        w.why[why as usize] += 1;
        w.cpu_bytes += bytes;
    });
}

/// Why the card's detile of level `mip` of `layout` was declined, by the pass's own checks
/// (`crate::detile_gpu`; the pass is not made here).
pub(crate) fn declined(layout: &cmac_formats::texture::Layout, mip: u32) -> Why {
    Why::Declined.refined(!crate::detile_gpu::enabled(), crate::detile_gpu::supports(layout, mip), crate::detile_gpu::pass_made())
}

/// `crate::mips::detile`: a piece of `bytes` was prepared for the card's detile.
#[inline]
pub(crate) fn to_card(on: bool, bytes: u64) {
    if on {
        with(|w| {
            w.to_card += 1;
            w.to_card_bytes += bytes;
        });
    }
}

/// `crate::mips::detile`: the clock for the CPU's detiles of a read (`None` off).
#[inline]
pub(crate) fn cpu_began(on: bool) -> Option<Instant> {
    on.then(Instant::now)
}

/// `crate::mips::detile`: the CPU's detiles of a read begun at `began` ended.
#[inline]
pub(crate) fn cpu_took(began: Option<Instant>) {
    if let Some(began) = began {
        let us = began.elapsed().as_micros() as u64;
        with(|w| w.cpu_us += us);
    }
}

/// [`super::minute_if`], on: the minute's fields onto `line`, its four events, and a new window.
pub(super) fn minute(line: &mut String) {
    let w = std::mem::take(&mut *WINDOW.lock().unwrap_or_else(|e| e.into_inner())).unwrap_or_default();
    line.push_str(&w.fields());
    for (code, aux, p) in w.events() {
        super::super::event(code, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(ops: u64, bytes: u64, us: u64) -> List {
        List { ops, upload_bytes: bytes, us, ..List::default() }
    }

    #[test]
    fn off_and_on_another_card_nothing_counts_or_reads_a_clock() {
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert!(!w0::on(), "the switch is never set in tests");
                assert!(list_began().is_none(), "off: no clock read for a list");
                list_sent(7, None, &[], 0);
                assert!(cpu_began(w0::on()).is_none());
                cpu_took(None);
                to_card(w0::on(), 100);
                to_cpu(w0::on(), Why::Declined, 100, || unreachable!("off: a declined piece is not looked at"));
            });
        }
        assert!(WINDOW.lock().unwrap_or_else(|e| e.into_inner()).is_none(), "off: no window was made");
    }

    #[test]
    fn a_list_counts_its_ops_by_kind() {
        let mut l = List::default();
        l.add(Kind::Upload, 3, 300);
        l.add(Kind::Card, 1, 50);
        l.add(Kind::Copy, 4, 0);
        l.add(Kind::Shows, 1, 0);
        assert_eq!((l.ops, l.uploads, l.card, l.copies, l.shows, l.bytes()), (4, 3, 1, 4, 1, 350));
    }

    #[test]
    fn long_lists_are_recorded_up_to_the_most_a_minute() {
        assert!(!long(LONG_OPS - 1, LONG_BYTES - 1, LONG_US - 1));
        assert!(long(LONG_OPS, 0, 0) && long(0, LONG_BYTES, 0) && long(0, 0, LONG_US));
        let mut w = Window::default();
        assert!(!w.list(list(1, 1, 1), Anchor::default()));
        let mut recorded = 0;
        for _ in 0..MOST_LONG + 5 {
            recorded += u64::from(w.list(list(LONG_OPS, 0, 0), Anchor::default()));
        }
        assert_eq!((recorded, w.long, w.long_recorded, w.lists), (MOST_LONG, MOST_LONG + 5, MOST_LONG, MOST_LONG + 6));
    }

    #[test]
    fn the_slowest_list_keeps_its_anchor() {
        let mut w = Window::default();
        w.list(list(2, 10, 50), Anchor { qpc: 1, frame: 10, submission: 100 });
        w.list(list(9, 20, 900), Anchor { qpc: 2, frame: 11, submission: 101 });
        w.list(list(3, 30, 70), Anchor { qpc: 3, frame: 12, submission: 102 });
        let (l, a) = w.slowest.unwrap();
        assert_eq!((l.us, a.frame, a.submission, a.qpc), (900, 11, 101, 2));
        assert_eq!((w.most_ops, w.most_us, w.sum.ops, w.sum.us), (9, 900, 14, 1020));
        let f = w.fields();
        assert!(f.starts_with("; mip handles' lists this minute (CMAC_AMD_W0_COUNTERS): 3 lists, 14 ops (most 9),"), "{f}");
        assert!(f.contains("(slowest 900 µs, 9 ops, 0.0 MB, at frame 11, submission 101, qpc 2)"), "{f}");
    }

    #[test]
    fn a_long_list_event_carries_its_anchor() {
        let l = List { ops: 300, us: 4000, upload_bytes: 5, card_bytes: 6, left_out: 2, ..List::default() };
        let a = Anchor { qpc: 99, frame: 3, submission: 4 };
        let (code, aux, p) = long_event(&l, &a);
        let [f, s] = mudskipper_blackbox::payload::unpack_u32x2(p[1]);
        let [o, u] = mudskipper_blackbox::payload::unpack_u32x2(p[2]);
        assert_eq!((code, aux, p[0], f, s, o, u, p[3]), (EV_LIST_LONG, 2, 99, 3, 4, 300, 4000, 11));
    }

    #[test]
    fn block_compressed_rows_are_four_texel_rows() {
        use windows::Win32::Graphics::Direct3D12::D3D12_PLACED_SUBRESOURCE_FOOTPRINT;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM};
        let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        (f.Footprint.RowPitch, f.Footprint.Height, f.Footprint.Depth) = (256, 64, 1);
        f.Footprint.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        assert_eq!(footprint_bytes(&f), 256 * 64);
        for bc in [DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_BC7_UNORM] {
            f.Footprint.Format = bc;
            assert_eq!(footprint_bytes(&f), 256 * 16);
        }
    }

    #[test]
    fn the_reasons_are_told_apart() {
        assert_eq!(Why::not_asked(true, true), Why::Hashes);
        assert_eq!(Why::not_asked(false, true), Why::CpuImage);
        assert_eq!(Why::not_asked(false, false), Why::TitleReads);
        assert_eq!(Why::Declined.refined(true, true, true), Why::Off);
        assert_eq!(Why::Declined.refined(false, false, true), Why::Format);
        assert_eq!(Why::Declined.refined(false, true, false), Why::NoPass);
        assert_eq!(Why::Declined.refined(false, true, true), Why::Declined);
        assert_eq!(Why::Shape.refined(true, false, false), Why::Shape, "only a declined one is refined");
        for (i, w) in Why::ALL.iter().enumerate() {
            assert_eq!(*w as usize, i);
        }
    }

    #[test]
    fn the_minute_events_pack_the_reasons_in_order() {
        let w = Window { why: [1, 2, 3, 4, 5, 6, 7, 8, 9], cpu_bytes: 10, ..Window::default() };
        let e = w.events();
        assert_eq!(e[2].0, EV_CPU_DETILE_WHY);
        assert_eq!(e[2].1, 9);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(e[2].2[0]), [1, 2]);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(e[2].2[3]), [7, 8]);
        assert_eq!(e[3], (EV_CPU_DETILE, 0, [10, 0, 0, 0]));
        assert!(w.fields().contains("kept check hashes 1, CPU image of level 0 2, title reads it 3,"));
    }
}
