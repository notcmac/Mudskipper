//! sc-barriers-13 counter (speed plan section 2-3, W0; 2026-12-26): each copy queue signal's bytes
//! by class, how long from its signal to the copy queue's finish, and how long the host queue put
//! behind it waited for it.
//!
//! The question it answers (PLAN.md row sc-barriers-13): is a late copy at the hour switch a long
//! copy (then p14-a5's kind-scoped waits, only past [`LONG_MS`]), or is the copy short (51-77 MB is
//! about 2-4 ms over the bus [estimate]) and the hitch a CPU stall elsewhere (thin_wait)?
//!
//! Where the numbers come from (`host::copylane`, this lane's file): `sent` adds each list's bytes
//! by `CopyClass` ([`add_sent`]); `signalled` takes them for the fence value ([`take_classes`]) and
//! the copy latency thread waits for the value on the fence (`SetEventOnCompletion`), as M0 does;
//! `behind` notes when a host queue was first told to wait for the value. At the finish
//! [`ended`] adds the signal to the window. The thread's wake-up is in the times (tens of µs
//! [read in code: M0's note]), so each time is an upper bound.
//!
//! Counts only with [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card, vendor 0x1002). Off, and
//! on every other card, no byte is added, `signalled` tracks a value only when M0 does
//! (`CMAC_CARD_TIMES` / `CMAC_COPY_LATENCY`, as before), nothing is recorded and nothing is said.
//! No command is recorded for a count in either case.
//!
//! Black box (codes of the `submission` lane):
//! - 802 `amd.copy_signal`, each window ([`window_payload`]), with the log line
//!   "copy signal: bytes heap/objects/taken/pieces, sent->ended ms, graphics wait ms ..." ([`text`]).
//! - 803 `amd.copy_signal_longest`, each window: the window's longest signal ([`signal_payload`]).
//! - 804 `amd.copy_signal_long`, at once from the latency thread: a signal of [`LONG_MS`] or more,
//!   with its own log line ([`long_text`]).

use std::sync::Mutex;

use super::super::w0::{self, Counter};

/// The window's event (`amd.copy_signal`).
pub const CODE_WINDOW: u16 = 802;
/// The window's longest signal (`amd.copy_signal_longest`).
pub const CODE_LONGEST: u16 = 803;
/// A long signal, at once (`amd.copy_signal_long`).
pub const CODE_LONG: u16 = 804;

/// A signal from its signal to its finish this long or longer is long: p14-a5's line (the row's
/// "only if the copy itself runs >20 ms").
pub const LONG_MS: u64 = 20;

/// The classes, in `host::CopyClass` order.
pub const CLASSES: usize = 4;
const CLASS_NAMES: [&str; CLASSES] = ["heap", "objects", "taken", "pieces"];

/// Bytes sent to the copy queue by class since its fence was last signalled (only while on).
static BYTES: [Counter; CLASSES] = [const { Counter::new() }; CLASSES];

/// Whether the counter runs: [`w0::on`].
#[inline]
pub fn on() -> bool {
    w0::on()
}

/// `host::copylane::sent`: a list's counts (per class, copies then bytes).
#[inline]
pub fn add_sent(counts: &[u64]) {
    let on = on();
    if !on {
        return;
    }
    for (class, bytes) in BYTES.iter().zip(counts.iter().skip(1).step_by(2)) {
        if *bytes != 0 {
            class.add_if(on, *bytes);
        }
    }
}

/// `host::copylane::signalled`: the bytes by class the signal covers, taken (zeros while off).
#[inline]
pub fn take_classes() -> [u64; CLASSES] {
    if !on() {
        return [0; CLASSES];
    }
    std::array::from_fn(|i| BYTES[i].take())
}

/// One finished (or lost) signal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signal {
    pub classes: [u64; CLASSES],
    /// µs from the signal to the copy queue's finish.
    pub sent_to_ended_us: u64,
    /// µs a host queue was behind it: from the wait placed to the finish (`None`: no queue waited
    /// for it on the card).
    pub wait_us: Option<u64>,
    /// The fence value.
    pub value: u64,
}

impl Signal {
    pub fn bytes(&self) -> u64 {
        self.classes.iter().sum()
    }
}

/// The window's signals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub signals: u64,
    pub classes: [u64; CLASSES],
    pub sent_to_ended_us: u64,
    pub most_us: u64,
    pub waits: u64,
    pub wait_us: u64,
    pub most_wait_us: u64,
    /// Signals of [`LONG_MS`] or more.
    pub long: u64,
    /// Signals not seen finished in the thread's second.
    pub lost: u64,
    /// The longest signal.
    pub longest: Signal,
}

impl Window {
    /// Adds one finished signal. Pure.
    pub fn add(&mut self, s: Signal) {
        self.signals += 1;
        for (sum, b) in self.classes.iter_mut().zip(s.classes) {
            *sum += b;
        }
        self.sent_to_ended_us += s.sent_to_ended_us;
        if s.sent_to_ended_us >= self.most_us {
            self.most_us = s.sent_to_ended_us;
            self.longest = s;
        }
        if let Some(w) = s.wait_us {
            self.waits += 1;
            self.wait_us += w;
            self.most_wait_us = self.most_wait_us.max(w);
        }
        if s.sent_to_ended_us >= LONG_MS * 1000 {
            self.long += 1;
        }
    }
}

static WINDOW: Mutex<Window> = Mutex::new(Window {
    signals: 0,
    classes: [0; CLASSES],
    sent_to_ended_us: 0,
    most_us: 0,
    waits: 0,
    wait_us: 0,
    most_wait_us: 0,
    long: 0,
    lost: 0,
    longest: Signal { classes: [0; CLASSES], sent_to_ended_us: 0, wait_us: None, value: 0 },
});

/// The latency thread saw `s` finish (`done`), or not within its second. Nothing unless [`on`].
pub fn ended(s: Signal, done: bool) {
    if !on() {
        return;
    }
    if !done {
        WINDOW.lock().unwrap_or_else(|e| e.into_inner()).lost += 1;
        return;
    }
    WINDOW.lock().unwrap_or_else(|e| e.into_inner()).add(s);
    if s.sent_to_ended_us >= LONG_MS * 1000 {
        super::super::event(CODE_LONG, 0, signal_payload(&s));
        tracing::info!("{}", long_text(&s));
    }
}

fn kb(bytes: u64) -> u64 {
    bytes.div_ceil(1024)
}

fn pack_u32x2(a: u64, b: u64) -> u64 {
    mudskipper_blackbox::payload::pack_u32x2(a.min(u64::from(u32::MAX)), b.min(u64::from(u32::MAX)))
}

/// Event 803 / 804's words: p0 heap KB | objects KB << 32; p1 taken KB | pieces KB << 32;
/// p2 sent->ended µs | graphics wait µs << 32 (0xFFFF_FFFF: no queue waited); p3 the fence value.
pub fn signal_payload(s: &Signal) -> [u64; 4] {
    let c = s.classes.map(kb);
    [
        pack_u32x2(c[0], c[1]),
        pack_u32x2(c[2], c[3]),
        pack_u32x2(s.sent_to_ended_us, s.wait_us.unwrap_or(u64::from(u32::MAX))),
        s.value,
    ]
}

/// Event 802's words (`aux`: the window's frames): p0 signals x10 | waited signals x10 << 16 |
/// long x10 << 32 | lost x10 << 48, a frame; p1 mean | most sent->ended µs; p2 graphics wait µs
/// a frame | most wait µs; p3 heap | objects | taken | pieces KB a frame (16 bits each).
pub fn window_payload(w: &Window, frames: f64) -> [u64; 4] {
    use mudskipper_blackbox::payload::{pack_u16x4, sat16};
    let frames = frames.max(1.0);
    let x10 = |v: u64| sat16((v as f64 * 10.0 / frames).round() as u64);
    let per = |v: u64| (v as f64 / frames).round() as u64;
    let c = w.classes.map(|b| sat16(kb(per(b))));
    [
        pack_u16x4(x10(w.signals), x10(w.waits), x10(w.long), x10(w.lost)),
        pack_u32x2(w.sent_to_ended_us / w.signals.max(1), w.most_us),
        pack_u32x2(per(w.wait_us), w.most_wait_us),
        pack_u16x4(c[0], c[1], c[2], c[3]),
    ]
}

fn classes_said(classes: &[u64; CLASSES], per: f64) -> String {
    classes.iter().map(|&b| format!("{:.0}", b as f64 / 1024.0 / per)).collect::<Vec<_>>().join("/")
}

fn ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

/// The window's log line.
pub fn text(w: &Window, frames: f64) -> String {
    let frames = frames.max(1.0);
    let n = |v: u64| v as f64 / frames;
    let l = &w.longest;
    let longest_wait = l.wait_us.map_or_else(|| "none".to_owned(), |us| format!("{:.2} ms", ms(us)));
    format!(
        "copy signal: {:.1} a frame; bytes {}/{}: {} KB a frame; sent->ended {:.2} ms on average, {:.2} ms the most; \
         graphics wait {:.2} ms a frame over {:.1} waits, {:.2} ms the most; the longest: bytes {} KB, sent->ended \
         {:.2} ms, graphics wait {longest_wait}; {:.2} a frame of {LONG_MS} ms or more, {:.2} not seen in 1 s \
         (sc-barriers-13 counter, CMAC_AMD_W0_COUNTERS)",
        n(w.signals),
        CLASS_NAMES[..2].join("/"),
        CLASS_NAMES[2..].join("/"),
        classes_said(&w.classes, frames),
        ms(w.sent_to_ended_us / w.signals.max(1)),
        ms(w.most_us),
        ms(w.wait_us) / frames,
        n(w.waits),
        ms(w.most_wait_us),
        classes_said(&l.classes, 1.0),
        ms(l.sent_to_ended_us),
        n(w.long),
        n(w.lost),
    )
}

/// A long signal's own line.
pub fn long_text(s: &Signal) -> String {
    let wait = s.wait_us.map_or_else(|| "none".to_owned(), |us| format!("{:.2} ms", ms(us)));
    format!(
        "copy signal {}: long, sent->ended {:.2} ms, graphics wait {wait}; bytes heap/objects/taken/pieces {} KB \
         (sc-barriers-13 counter, CMAC_AMD_W0_COUNTERS)",
        s.value,
        ms(s.sent_to_ended_us),
        classes_said(&s.classes, 1.0),
    )
}

/// Each window (`host::copylane::window`): the events and the line, then the window starts again.
/// Nothing at all unless [`on`].
pub fn window(frames: f64) {
    if !on() {
        return;
    }
    let w = std::mem::take(&mut *WINDOW.lock().unwrap_or_else(|e| e.into_inner()));
    if frames <= 0.0 || (w.signals == 0 && w.lost == 0) {
        return;
    }
    let aux = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::super::event(CODE_WINDOW, aux, window_payload(&w, frames));
    if w.signals != 0 {
        super::super::event(CODE_LONGEST, aux, signal_payload(&w.longest));
    }
    tracing::info!("{}", text(&w, frames));
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::payload::{unpack_u16x4, unpack_u32x2};

    fn signal(classes: [u64; CLASSES], us: u64, wait: Option<u64>, value: u64) -> Signal {
        Signal { classes, sent_to_ended_us: us, wait_us: wait, value }
    }

    #[test]
    fn the_window_keeps_the_longest_and_the_waits() {
        let mut w = Window::default();
        w.add(signal([1 << 20, 0, 0, 0], 800, None, 7));
        w.add(signal([0, 4 << 20, 0, 2 << 20], 25_000, Some(21_000), 8));
        w.add(signal([0, 0, 1 << 10, 0], 300, Some(100), 9));
        assert_eq!(w.signals, 3);
        assert_eq!(w.long, 1);
        assert_eq!(w.waits, 2);
        assert_eq!(w.wait_us, 21_100);
        assert_eq!(w.most_wait_us, 21_000);
        assert_eq!(w.longest.value, 8);
        assert_eq!(w.longest.bytes(), 6 << 20);

        let p = window_payload(&w, 10.0);
        assert_eq!(unpack_u16x4(p[0]), [3, 2, 1, 0]);
        assert_eq!(unpack_u32x2(p[1]), [26_100 / 3, 25_000]);
        assert_eq!(unpack_u32x2(p[2]), [2_110, 21_000]);
        assert_eq!(unpack_u16x4(p[3]), [103, 410, 1, 205]);

        let s = signal_payload(&w.longest);
        assert_eq!(unpack_u32x2(s[0]), [0, 4096]);
        assert_eq!(unpack_u32x2(s[1]), [0, 2048]);
        assert_eq!(unpack_u32x2(s[2]), [25_000, 21_000]);
        assert_eq!(s[3], 8);
        assert_eq!(unpack_u32x2(signal_payload(&signal([0; 4], 5, None, 1))[2]), [5, u64::from(u32::MAX)]);

        let line = text(&w, 10.0);
        assert!(line.starts_with("copy signal: 0.3 a frame; bytes heap/objects/taken/pieces: 102/410/0/205 KB"), "{line}");
        assert!(line.contains("the longest: bytes 0/4096/0/2048 KB, sent->ended 25.00 ms, graphics wait 21.00 ms"), "{line}");
        assert!(long_text(&w.longest).starts_with("copy signal 8: long, sent->ended 25.00 ms"));
    }

    /// NVIDIA (any card but 0x1002), and AMD with the counters unset: no byte is kept, the signal
    /// takes nothing, no signal is added and the window says nothing.
    #[test]
    fn off_and_on_other_cards_nothing_is_counted() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                if amd && w0::on() {
                    return; // CMAC_AMD_W0_COUNTERS set in this test's environment: not the off path.
                }
                assert!(!on());
                add_sent(&[1, 4096, 2, 8192, 0, 0, 1, 64]);
                assert!(BYTES.iter().all(|c| c.get() == 0));
                assert_eq!(take_classes(), [0; CLASSES]);
                ended(signal([1, 2, 3, 4], 30_000, Some(1), 1), true);
                ended(Signal::default(), false);
                assert_eq!(*WINDOW.lock().unwrap(), Window::default());
                window(60.0);
            });
        }
    }
}
