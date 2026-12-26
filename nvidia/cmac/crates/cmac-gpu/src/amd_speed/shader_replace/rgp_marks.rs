//! sc-everything-16 (F0178): `CMAC_AMD_RGP_MARKS`, profiling only. Why the RN/RNI captures held
//! no cmac "ours:" marks and none of the title's PIX markers, and a switch that sends both where
//! AMD's GPU profiler reads them.
//!
//! What was found (2026-12-26):
//! - "ours:" marks [read in code + measured]: `crate::cardzones::marked` writes the marker only
//!   behind the card timer (`cardzones::mark` returns at `!on()`, which needs `CMAC_CARD_TIMES`,
//!   `CMAC_CARD_PASS_TIMES`, the sampler or the profiler build), and every marker comes with a
//!   timestamp `EndQuery`. RN ran without the timer: 0 marks; RP ran with it: 2,189 marks. So the
//!   driver route itself works for an ANSI (metadata 0) marker; what was missing is a marker
//!   without the timer, and one that does not bring the timer's own cost into the capture.
//! - The title's PIX markers [read in code; cause not measured]: `crate::list` decodes them
//!   (only with `CMAC_PIX_MARKERS`) and `HostList::pix_set_marker` / `pix_begin_event` send them
//!   as UTF-16 (metadata 1, `pix::METADATA_UNICODE`). Only the driver's own 6 markers arrived.
//!   Either the title records none on this path, or the UTF-16 form does not reach the driver
//!   under `DRIVER_RETAIL` while the ANSI form does [estimate]. The counts below say which.
//! - `CMAC_NAME_OBJECTS` [read in code + measured]: names reach the host objects through
//!   `ID3D12Object::SetName` (`crate::host::name`), after the pipeline is made; RGP's pipeline
//!   names (PsoCorrelation) were all empty with it on. D3D12 has no driver call for an object's
//!   name [estimate], so no cheap fix exists on our side; the untimed marks name each pipeline's
//!   programs in the trace instead (draws marked by pipeline, as with the timer).
//!
//! With the switch on, an AMD card, `CMAC_DRIVER_MARKERS` working (the preview runtime), and the
//! card timer off: each `cardzones::mark` at a change of kind writes `SetMarker("ours: <phase> /
//! <kind>")` alone (no timestamp, no query heap, no read-back), and draws are marked by pipeline.
//! The title's PIX markers (with `CMAC_PIX_MARKERS=1`) go to the host list as ANSI. Counts (with
//! `CMAC_AMD_W0_COUNTERS` too): markers seen, sent to the host, sent as ANSI, untimed marks.
//! Off (the default), on any other card, or without driver markers: nothing changes; the hooks
//! cost one relaxed load (`crate::host::driver_markers_on`, false on every non-AMD card).

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use super::super::{Switch, w0};

/// The switch (an on word: `1`, `on`, `true`, `yes`). AMD only, off by default, profiling only.
pub const RGP_MARKS: &str = "CMAC_AMD_RGP_MARKS";

static SWITCH: Switch = Switch::new(RGP_MARKS);

/// Black-box code: the switch found on (once, at its first use). aux = [`Plan::bits`]; p0 =
/// driver markers on (0/1); p1 = card timer on (0/1); p2 = title PIX forwarding on (0/1); p3 = W0
/// counters on (0/1).
pub const EV_RGP_MARKS: u16 = 775;

/// Black-box code: the counts (with `CMAC_AMD_W0_COUNTERS`), every [`REPORT_FRAMES`] frames and at
/// each `CMAC_CARD_TIMES` report. aux = frames (capped at 0x7fff); p0 = `pack_u32x2(seen,
/// not forwarded)`; p1 = sent to a host list; p2 = of those as ANSI; p3 = untimed "ours:" marks.
pub const EV_RGP_MARK_COUNTS: u16 = 776;

/// Frames between two count lines.
pub const REPORT_FRAMES: u64 = 600;

/// `SetMarker`'s ANSI metadata (the form the "ours:" marks reached RGP in).
#[allow(dead_code)] // (Until the registry applies the hooks, hooks/shader-replace.md.)
const METADATA_ANSI: u32 = 0;

/// The longest marker text sent, in bytes (the PIX decoder's own cap, `pix::wire`).
const MAX_TEXT: usize = 1024;

/// What the switch does in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Plan {
    /// "ours:" marks without the card timer: `SetMarker` alone.
    pub untimed: bool,
    /// The title's PIX markers to the host list as ANSI.
    pub ansi: bool,
}

impl Plan {
    pub const fn bits(self) -> u16 {
        self.untimed as u16 | (self.ansi as u16) << 1
    }
}

/// The plan: `on` = the switch on an AMD card; `driver` = the annotations reach the driver
/// (`CMAC_DRIVER_MARKERS` took); `timer` = the card timer marks already (pure, for the tests).
pub const fn plan_for(on: bool, driver: bool, timer: bool) -> Plan {
    Plan { untimed: on && driver && !timer, ansi: on && driver }
}

/// This run's plan. The driver-markers load comes first: false on every card but an AMD one
/// with `CMAC_DRIVER_MARKERS`, so the switch is not even looked at elsewhere.
#[inline]
fn plan() -> Plan {
    if !crate::host::driver_markers_on() {
        return Plan::default();
    }
    plan_for(SWITCH.on(), true, crate::cardzones::on())
}

/// Whether "ours:" marks are written without the timer (`crate::cardzones::mark`'s `!on()` path
/// and `draws_by_pipeline`).
#[allow(dead_code)] // (Until the registry applies the hooks.)
#[inline]
pub(crate) fn untimed() -> bool {
    let on = plan().untimed;
    if on {
        noted();
    }
    on
}

/// The text of an "ours:" mark, as the timed marks write it (`crate::cardzones::marked`): ANSI,
/// NUL-terminated.
pub fn mark_text(scope: Option<&str>, name: &str) -> Vec<u8> {
    ansi(&format!("ours: {} / {}", scope.unwrap_or("no phase"), name))
}

/// `text` as ANSI bytes for a marker: ASCII kept, anything else `?`, no NUL inside, at most
/// [`MAX_TEXT`] bytes, NUL-terminated.
pub fn ansi(text: &str) -> Vec<u8> {
    let mut out: Vec<u8> = text
        .chars()
        .filter(|&c| c != '\0')
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .take(MAX_TEXT - 1)
        .collect();
    out.push(0);
    out
}

static SEEN: w0::Counter = w0::Counter::new();
static NOT_FORWARDED: w0::Counter = w0::Counter::new();
static TO_HOST: w0::Counter = w0::Counter::new();
static AS_ANSI: w0::Counter = w0::Counter::new();
static UNTIMED: w0::Counter = w0::Counter::new();
static LAST_REPORT: AtomicU64 = AtomicU64::new(0);

/// An untimed "ours:" mark into `list` (the list's quiet use: no held command is let out and the
/// list does not count as worked, so nothing else it records moves). Only where [`untimed`] said
/// yes.
#[allow(dead_code)] // (Until the registry applies the hooks.)
pub(crate) fn untimed_mark(list: &ID3D12GraphicsCommandList, scope: Option<&str>, name: &str) {
    let text = mark_text(scope, name);
    // SAFETY: an open list; the runtime copies the bytes on record.
    unsafe { list.SetMarker(METADATA_ANSI, Some(text.as_ptr().cast()), text.len() as u32) };
    UNTIMED.add(1);
    report_maybe();
}

/// A title PIX marker decoded (`crate::list`'s `apply_pix_marker_if`, before it forwards):
/// counted, with whether forwarding is on.
#[allow(dead_code)] // (Until the registry applies the hooks.)
#[inline]
pub(crate) fn title_seen(forward: bool) {
    if !w0::on() {
        return;
    }
    SEEN.add(1);
    NOT_FORWARDED.add(u64::from(!forward));
    report_maybe();
}

/// A title PIX `SetMarker` (`begin` false) or `BeginEvent` (true) about to go to the host list
/// (`HostList::pix_set_marker` / `pix_begin_event`). With [`Plan::ansi`] it is sent here as ANSI
/// and this says true: the caller then sends no UTF-16 copy. Else false, and the caller sends it
/// as before. Takes the host list's `Rec` itself, not the list: its `Deref` is a command (it
/// counts one for the barrier cut's window and the query segments and lets held commands out),
/// so it runs here only on the ANSI path, once, where the old call ran it; off, the caller's own
/// statement is the only use and nothing it counts moves (review fix, 2026-12-26).
#[allow(dead_code)] // (Until the registry applies the hooks.)
#[inline]
pub(crate) fn title_to_host(rec: &crate::rec::Rec, begin: bool, name: &str) -> bool {
    TO_HOST.add(1);
    if !plan().ansi {
        return false;
    }
    noted();
    let list: &ID3D12GraphicsCommandList = rec;
    let text = ansi(name);
    // SAFETY: an open list; the runtime copies the bytes on record.
    unsafe {
        if begin {
            list.BeginEvent(METADATA_ANSI, Some(text.as_ptr().cast()), text.len() as u32);
        } else {
            list.SetMarker(METADATA_ANSI, Some(text.as_ptr().cast()), text.len() as u32);
        }
    }
    AS_ANSI.add(1);
    true
}

/// The switch's line and event, once, at its first use.
fn noted() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let timer = crate::cardzones::on();
        let plan = plan_for(SWITCH.on(), crate::host::driver_markers_on(), timer);
        let forward = crate::pix::forward_enabled();
        tracing::info!(
            untimed = plan.untimed,
            ansi = plan.ansi,
            timer,
            title_forward = forward,
            counts = w0::on(),
            "{}",
            plan_line(plan, timer, forward)
        );
        super::super::event(
            EV_RGP_MARKS,
            plan.bits(),
            [1, u64::from(timer), u64::from(forward), u64::from(w0::on())],
        );
    });
}

/// The switch's log line.
pub fn plan_line(plan: Plan, timer: bool, forward: bool) -> String {
    format!(
        "rgp marks: ours: marks untimed (SetMarker only, no timestamps) {}; title PIX markers as ANSI {}{} \
         ({RGP_MARKS}, AMD only, profiling)",
        if plan.untimed {
            "on"
        } else if timer {
            "off (the card timer marks)"
        } else {
            "off"
        },
        if plan.ansi { "on" } else { "off" },
        if forward { "" } else { " (CMAC_PIX_MARKERS is not forwarding: none to send)" },
    )
}

/// The counts' line.
pub fn counts_line(frames: u64, [seen, not_forwarded, to_host, as_ansi, untimed]: [u64; 5]) -> String {
    format!(
        "rgp marks: title PIX markers seen {seen} (not forwarded {not_forwarded}), sent to host lists {to_host} \
         (as ANSI {as_ansi}); ours: marks untimed {untimed}; over {frames} frames"
    )
}

/// Every [`REPORT_FRAMES`] frames, the counts (one load when it is not time).
#[allow(dead_code)] // (Until the registry applies the hooks.)
fn report_maybe() {
    let frame = crate::rev5::frame();
    let last = LAST_REPORT.load(Relaxed);
    if frame >= last + REPORT_FRAMES && LAST_REPORT.compare_exchange(last, frame, Relaxed, Relaxed).is_ok() {
        report(frame - last);
    }
}

/// The counts now (the lane's `card_rows`, at each `CMAC_CARD_TIMES` report: none of this
/// lane's rows, the line only).
pub(crate) fn report_now(frames: f64) {
    if w0::on() {
        LAST_REPORT.store(crate::rev5::frame(), Relaxed);
        report(frames as u64);
    }
}

fn report(frames: u64) {
    let counts = [SEEN.take(), NOT_FORWARDED.take(), TO_HOST.take(), AS_ANSI.take(), UNTIMED.take()];
    if counts.iter().all(|&n| n == 0) && !SWITCH.on() {
        return;
    }
    tracing::info!("{}", counts_line(frames, counts));
    let [seen, not_forwarded, to_host, as_ansi, untimed] = counts;
    super::super::event(
        EV_RGP_MARK_COUNTS,
        frames.min(0x7fff) as u16,
        [mudskipper_blackbox::payload::pack_u32x2(seen, not_forwarded), to_host, as_ansi, untimed],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgp_marks_do_nothing_off_amd_or_without_driver_markers() {
        // Off, another card, or no driver route: nothing at all.
        for (on, driver, timer) in [(false, true, false), (true, false, false), (false, false, true), (false, true, true)] {
            assert_eq!(plan_for(on, driver, timer), Plan::default(), "{on} {driver} {timer}");
        }
        // With the timer on, its own marks stay as they are (no second marker); ANSI still.
        assert_eq!(plan_for(true, true, true), Plan { untimed: false, ansi: true });
        assert_eq!(plan_for(true, true, false), Plan { untimed: true, ansi: true });
        assert_eq!(Plan { untimed: true, ansi: true }.bits(), 3);
        // As a card that is not AMD's: the switch says off whatever is set.
        super::super::super::test_card(false, || assert!(!SWITCH.on()));
        // In a test run no host is made: no driver markers, so the hooks change nothing.
        assert!(!crate::host::driver_markers_on());
        assert!(!untimed());
        assert!(super::super::super::plan_code(EV_RGP_MARKS) && super::super::super::plan_code(EV_RGP_MARK_COUNTS));
        assert!([EV_RGP_MARKS, EV_RGP_MARK_COUNTS].iter().all(|c| (772..=779).contains(c)));
    }

    #[test]
    fn the_untimed_mark_text_is_the_timed_one() {
        // `cardzones::marked`: format!("ours: {} / {}\0", scope.unwrap_or("no phase"), name).
        assert_eq!(mark_text(Some("phase 11"), "dispatches cs 39f0"), b"ours: phase 11 / dispatches cs 39f0\0");
        assert_eq!(mark_text(None, "list start"), b"ours: no phase / list start\0");
    }

    #[test]
    fn ansi_is_bounded_nul_terminated_and_ascii() {
        assert_eq!(ansi("Lighting"), b"Lighting\0");
        assert_eq!(ansi("a\0b"), b"ab\0");
        assert_eq!(ansi("π x"), b"? x\0");
        let long = ansi(&"x".repeat(5000));
        assert_eq!(long.len(), MAX_TEXT);
        assert_eq!(long.last(), Some(&0));
    }

    #[test]
    fn the_lines_say_what_ran() {
        assert_eq!(
            plan_line(Plan { untimed: true, ansi: true }, false, true),
            "rgp marks: ours: marks untimed (SetMarker only, no timestamps) on; title PIX markers as ANSI on \
             (CMAC_AMD_RGP_MARKS, AMD only, profiling)"
        );
        assert!(plan_line(Plan { untimed: false, ansi: true }, true, false).contains("off (the card timer marks)"));
        assert_eq!(
            counts_line(600, [10, 0, 9, 9, 4000]),
            "rgp marks: title PIX markers seen 10 (not forwarded 0), sent to host lists 9 (as ANSI 9); ours: marks \
             untimed 4000; over 600 frames"
        );
    }
}
