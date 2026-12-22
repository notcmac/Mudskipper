//! `device_lost` (2026-12-18): the card was lost (device removed: a hang the
//! driver reset, or a page fault), from the [`EventKind::DeviceLostContext`]
//! event the GPU crate records once, and, with the device-removed data
//! (`MUD_D3D12_DRED`, in every build since lane r-gpu), the [`EventKind::DeviceLostDred`]
//! summary: the program of the first command that did not finish, and the
//! faulting address. The hangs at the user's save (2026-12-18) stopped in
//! the ray-binned V-buffer trace; the verdict names the program so the next
//! run can skip it (`MUD_RT_DISPATCH_SKIP`) or look at its loops.

use super::{Severity, Step, Verdict, View};
use crate::schema::EventKind;

/// Removal reasons by HRESULT (the low 32 bits of `reason`).
fn reason_name(code: u64) -> &'static str {
    match code as u32 {
        0x887A_0006 => "the card hung (DXGI_ERROR_DEVICE_HUNG)",
        0x887A_0005 => "the device was removed (DXGI_ERROR_DEVICE_REMOVED)",
        0x887A_0007 => "the device was reset (DXGI_ERROR_DEVICE_RESET)",
        0x887A_0020 => "the driver failed inside (DXGI_ERROR_DRIVER_INTERNAL_ERROR)",
        0x8007_000E => "out of memory (E_OUTOFMEMORY)",
        0 => "reason not read",
        _ => "another reason",
    }
}

/// The detector.
pub fn device_lost(view: &View<'_>) -> Vec<Verdict> {
    let lost: Vec<_> = view.events_of(EventKind::DeviceLostContext).collect();
    let dred: Vec<_> = view.events_of(EventKind::DeviceLostDred).collect();
    let Some(first) = lost.first().or(dred.first()) else {
        return Vec::new();
    };
    let summary = dred.first();
    let program = summary.filter(|e| e.p[0] != 0).map(|e| format!("{:016x}", e.p[0]));
    let fault = summary.map_or(0, |e| e.p[1]);
    let title = match (&program, fault) {
        (Some(p), 0) => format!("the card was lost while running program {p}"),
        (Some(p), _) => format!("the card was lost with a page fault, program {p} unfinished"),
        (None, va) if va != 0 => format!("the card was lost with a page fault at {va:#x}"),
        _ => "the card was lost (device removed)".to_owned(),
    };
    let mut v = Verdict::new(Severity::Critical, title);
    let reason = lost.first().map_or(0, |e| e.p[0]);
    v.what = format!(
        "{} (reason {:#x}) at frame {}",
        reason_name(reason),
        reason as u32,
        lost.first().map_or(u64::from(first.frame), |e| e.p[3])
    );
    if let Some(e) = lost.first().filter(|e| e.p[1] > e.p[2]) {
        v.what.push_str(&format!("; the host fence {} behind (signalled {}, completed {})", e.p[1] - e.p[2], e.p[1], e.p[2]));
    }
    if let Some(e) = summary {
        let note = view.note(e.id).unwrap_or("");
        v.what.push_str(&format!(
            "; device-removed data: {} list(s) stopped, the first unfinished command {}{}",
            e.p[3],
            e.p[2],
            if note.is_empty() { String::new() } else { format!(" ({note})") }
        ));
    }
    v.cause = match (&program, fault) {
        (Some(p), 0) => format!(
            "program {p} did not finish: a loop in it that does not end (a wave loop waiting on a lane that left, an unbounded \
             walk), or far more groups than it should run; with no page fault it is a hang, not a bad address"
        ),
        (Some(p), _) => format!("a shader read or wrote an address the card has not mapped while program {p} ran"),
        (None, va) if va != 0 => "a shader read or wrote an address the card has not mapped".to_owned(),
        _ => "not known without the device-removed data (MUD_D3D12_DRED=light says which list and command; a diagnostics build with MUD_D3D12_DRED=1 names the program)".to_owned(),
    };
    v.confidence = if program.is_some() { 0.7 } else { 0.3 };
    let cited: Vec<_> = lost.iter().chain(dred.iter()).collect();
    let a = cited.iter().map(|e| (e.us, u64::from(e.frame))).min().unwrap_or_default();
    let b = cited.iter().map(|e| (e.us, u64::from(e.frame))).max().unwrap_or_default();
    v.us = (a.0, b.0);
    v.frames = (a.1, b.1);
    for e in &cited {
        v.events.push(e.id);
        v.steps.push(Step {
            us: e.us,
            frame: e.frame.into(),
            text: if e.kind() == Some(EventKind::DeviceLostDred) {
                format!("device-removed data: program {:016x}, page fault {:#x}, command {}", e.p[0], e.p[1], e.p[2])
            } else {
                format!("device lost: {}", reason_name(e.p[0]))
            },
        });
    }
    if summary.is_none() {
        v.missing.push("the device-removed data (MUD_D3D12_DRED=light in any build; =1 in a diagnostics build names the program): the list and command that did not finish".into());
    }
    compaction(view, &mut v);
    if let Some(p) = &program {
        v.next.push(format!("MUD_RT_DISPATCH_SKIP={p} (if it is a replaced ray-tracing program) to confirm it is the one"));
        v.next.push("look at its loops: wave loops (WaveActiveAnyTrue) and for(;;) with data-dependent exits".into());
    }
    v.key = format!("device_lost:{}", program.as_deref().unwrap_or("?"));
    vec![v]
}

/// Host compaction's part (2026-12-18): with `MUD_RT_HOST_COMPACT` on (the
/// session's setting, or an [`EventKind::RtCompaction`] tally saying so) a
/// lost card is told with what it did and whether the title saw the host's
/// compaction bit (`MUD_RT_COMPACT_HIDDEN`, aux bit 2). Levels larger than
/// their range are told whatever the setting, as a count only: every host
/// structure lies in a host lease sized for the flags built, so they write
/// into nothing of the title's (the over-range theory of the losses was
/// refuted, 2026-12-18).
fn compaction(view: &View<'_>, v: &mut Verdict) {
    let tallies: Vec<_> = view.events_of(EventKind::RtCompaction).collect();
    let on = view.meta("settings.rt_host_compact") == Some("on") || tallies.iter().any(|e| e.aux & 1 != 0);
    let hidden = view.meta("settings.rt_compact_hidden") == Some("on") || tallies.iter().any(|e| e.aux & 4 != 0);
    let sum = |f: &dyn Fn(&crate::schema::EventRec) -> u64| tallies.iter().map(|e| f(e)).sum::<u64>();
    let half = |w: u64, i: usize| crate::payload::unpack_u32x2(w)[i];
    let (allowed, dropped) = (sum(&|e| half(e.p[0], 0)), sum(&|e| half(e.p[1], 0)));
    let (hid_posts, hid_copies) = (sum(&|e| half(e.p[0], 1)), sum(&|e| half(e.p[1], 1)));
    let over_rehydrated = sum(&|e| half(e.p[2], 0));
    let over_built = sum(&|e| half(e.p[2], 1));
    if over_rehydrated + over_built > 0 {
        v.cause.push_str(&format!(
            "; {} ray-tracing bottom levels were built larger than the range the title gave them ({over_rehydrated} rehydrated, \
             {over_built} built; they lie in host leases of their own size, so this is a count, not a write past the range)",
            over_rehydrated + over_built
        ));
    }
    if on {
        v.cause.push_str(&format!(
            "; host compaction was on (MUD_RT_HOST_COMPACT=1): {allowed} levels built with compaction allowed, {dropped} built \
             as asked for the title's range; {}",
            if hidden {
                format!("hidden from the title (MUD_RT_COMPACT_HIDDEN): {hid_posts} compacted-size posts told the full size, {hid_copies} compacting copies made clones")
            } else {
                "VISIBLE to the title (MUD_RT_COMPACT_HIDDEN=0: its posts, copies and prebuild sizes carried the host's bit)".into()
            }
        ));
        if !hidden {
            v.next.push("MUD_RT_COMPACT_HIDDEN=1 (the default with compaction) to tell whether what the title sees is the cause".into());
        }
        v.next.push("MUD_RT_HOST_COMPACT=0 (the default) to tell whether host compaction is part of it".into());
    }
}

/// The first structure mapping this close to the loss is the ray-tracing
/// start's signature (lane rw-devlost, 2026-12-20: 82.7, 127.1 and 129.5 ms
/// in three of the four losses of 2026-12-19/20).
const RT_START_MS: u64 = 1000;

/// `device_lost_flights` (detector 170, lane rw-devlost, 2026-12-20): what
/// the submissions in the air carried when the card was lost
/// ([`EventKind::DeviceLostFlights`], event 275), and whether the loss came
/// within a second of host ray tracing's first structure memory mapping
/// (the start of ray tracing). Critical; the features that acted in the
/// submissions still on the card are named, with the A/B that tells them
/// apart.
pub fn device_lost_flights(view: &View<'_>) -> Vec<Verdict> {
    let Some(e) = view.events_of(EventKind::DeviceLostFlights).next() else {
        return Vec::new();
    };
    let half = |w: u64, i: usize| crate::payload::unpack_u32x2(w)[i];
    let in_air = e.p[0];
    let (recorded, skipped) = (half(e.p[1], 0), half(e.p[1], 1));
    let (maps, unmaps) = (half(e.p[2], 0), half(e.p[2], 1));
    let (narrowed, first_ms) = (half(e.p[3], 0), half(e.p[3], 1));
    let first = (first_ms != u64::from(u32::MAX)).then_some(first_ms);
    let at_start = first.is_some_and(|ms| ms <= RT_START_MS);
    let title = if at_start {
        format!("the card was lost {} ms after host ray tracing's first structure memory mapping (the ray-tracing start)", first_ms)
    } else {
        format!("the card was lost with {in_air} submission call(s) not seen finished")
    };
    let mut v = Verdict::new(Severity::Critical, title);
    v.what = format!(
        "the calls not seen finished: {in_air}, carrying {recorded} structures recorded, {skipped} top levels left out \
         (MUD_RT_SKIP_DEAD_TOPS), {maps} structure chunks mapped and {unmaps} mapped to NULL, {narrowed} barriers narrowed \
         to compute (MUD_BARRIER_COMPUTE_SCOPE); the first structure mapping {}",
        first.map_or("never".to_owned(), |ms| format!("{ms} ms before the loss"))
    );
    v.cause = "not proven: the suspects are what acted in the submissions on the card (the losses of 2026-12-19/20 came only \
               with the Phase B defaults of 2026-12-19 on: 4 of about 61 launches, none in about 56 with them off). Since then \
               the in-place indirect fetch race was found and fixed (MUD_RT_COUNTS: 8 of 8 loads clean after 9 of 13 lost; \
               MUD_INDIRECT_PLACE_SYNC=3 on by default: 4 of 4 clean): the barrier narrowing most likely widened that race's \
               window (the command processor runs further ahead without the full waits) and was not a hazard of its own"
        .into();
    // (Design C5 3.4: with the strict proof on, a loss with barriers narrowed in the air means a shape the proof missed.)
    let strict_narrowing = view.events_of(EventKind::BarrierScope).last().is_some_and(|s| s.p[3] & 3 == 3);
    if skipped > 0 {
        v.next.push("A/B MUD_RT_SKIP_DEAD_TOPS=0: top levels were left out in the submissions on the card".into());
    }
    if narrowed > 0 {
        v.next.push("A/B MUD_BARRIER_COMPUTE_SCOPE=0: barriers were narrowed in the submissions on the card".into());
    }
    if narrowed > 0 && strict_narrowing {
        v.next.push(
            "a loss with the strict narrowing on: MUD_BARRIER_COMPUTE_SCOPE stays 0 until its shape is named; rerun the 40-load crash \
             test with MUD_D3D12_DRED=faults until it reproduces; if the faulting address is an indirect-argument or count buffer, \
             the strict proof missed a shape (keep it wide in widened.rs strict_keeps)"
                .into(),
        );
    }
    if unmaps > 0 {
        v.next.push("Structure chunks went to NULL in the submissions on the card: check what still named them (crates/mudskipper-gpu/src/rt/sparse.rs)".into());
    }
    if at_start || maps > 0 {
        v.next.push("MUD_D3D12_DRED=faults (any build), launched until a loss: the faulting address against the report's structure chunk ranges".into());
    }
    v.confidence = if at_start { 0.5 } else { 0.3 };
    v.us = (e.us, e.us);
    v.frames = (e.frame.into(), e.frame.into());
    v.events.push(e.id);
    v.steps.push(Step { us: e.us, frame: e.frame.into(), text: v.what.clone() });
    v.key = format!("device_lost_flights:{}", if at_start { "rt_start" } else { "later" });
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Source, View};

    /// The loss of play-1797757058 in the event's form: the first mapping
    /// 83 ms before, 3 calls in the air with 37 structures, 657 chunks
    /// mapped, 7 barriers narrowed.
    #[test]
    fn a_loss_at_the_ray_tracing_start_is_named_with_what_acted() {
        use crate::payload::pack_u32x2;
        assert!(device_lost_flights(&view(&[])).is_empty());
        let events = [ev(1, EventKind::DeviceLostFlights, [3, pack_u32x2(37, 1), pack_u32x2(657, 0), pack_u32x2(7, 83)])];
        let v = &device_lost_flights(&view(&events))[0];
        assert_eq!(v.severity, Severity::Critical);
        assert!(v.title.contains("83 ms after host ray tracing's first structure memory mapping"), "{}", v.title);
        assert!(v.what.contains("3, carrying 37 structures recorded, 1 top levels left out"), "{}", v.what);
        assert!(v.next.iter().any(|n| n.contains("MUD_RT_SKIP_DEAD_TOPS=0")));
        assert!(v.next.iter().any(|n| n.contains("MUD_BARRIER_COMPUTE_SCOPE=0")));
        assert!(v.next.iter().any(|n| n.contains("MUD_D3D12_DRED=faults")));
        assert_eq!(v.key, "device_lost_flights:rt_start");
        assert!(v.cause.contains("in-place indirect fetch race was found and fixed"), "{}", v.cause);
        // (Design C5 3.4) Narrowed in the air with the strict proof on: the next step names the rerun.
        assert!(!v.next.iter().any(|n| n.contains("strict narrowing")));
        let strict = [ev(1, EventKind::BarrierScope, [pack_u32x2(700, 210), pack_u32x2(270, 60), 0, 3]), events[0]];
        let v = &device_lost_flights(&view(&strict))[0];
        assert!(v.next.iter().any(|n| n.contains("strict narrowing on") && n.contains("MUD_D3D12_DRED=faults")), "{:?}", v.next);
        // Without the strict proof, or dry: not that step.
        for flags in [1, 2 | 4] {
            let other = [ev(1, EventKind::BarrierScope, [0, 0, 0, flags]), events[0]];
            assert!(!device_lost_flights(&view(&other))[0].next.iter().any(|n| n.contains("strict narrowing")));
        }
        // Mid-run, chunks to NULL in the air, no mapping ever told: later.
        let events = [ev(2, EventKind::DeviceLostFlights, [5, 0, pack_u32x2(0, 14), pack_u32x2(0, u64::from(u32::MAX))])];
        let v = &device_lost_flights(&view(&events))[0];
        assert!(v.title.contains("5 submission call(s)"), "{}", v.title);
        assert!(v.what.contains("the first structure mapping never"), "{}", v.what);
        assert!(v.next.iter().any(|n| n.contains("mapped to NULL") || n.contains("went to NULL")));
        assert_eq!(v.key, "device_lost_flights:later");
    }
    use crate::schema::EventRec;

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: 7, kind: kind as u16, p, ..EventRec::default() }
    }

    fn view<'a>(events: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_lost_says_nothing() {
        assert!(device_lost(&view(&[])).is_empty());
    }

    #[test]
    fn the_unfinished_program_is_named() {
        let events = [
            ev(1, EventKind::DeviceLostContext, [0x887A_0006, 10, 8, 7]),
            ev(2, EventKind::DeviceLostDred, [0x6d7f_e774_5ab9_c6d8, 0, 101, 9]),
        ];
        let out = device_lost(&view(&events));
        assert_eq!(out.len(), 1);
        let v = &out[0];
        assert_eq!(v.severity, Severity::Critical);
        assert!(v.title.contains("6d7fe7745ab9c6d8"), "{}", v.title);
        assert!(v.what.contains("hung") && v.what.contains("2 behind"), "{}", v.what);
        assert!(v.next.iter().any(|n| n.contains("MUD_RT_DISPATCH_SKIP=6d7fe7745ab9c6d8")));
        assert_eq!(v.events, vec![1, 2]);
    }

    #[test]
    fn without_the_data_it_asks_for_it() {
        let events = [ev(1, EventKind::DeviceLostContext, [0x887A_0005, 0, 0, 7])];
        let v = &device_lost(&view(&events))[0];
        assert_eq!(v.title, "the card was lost (device removed)");
        assert!(!v.missing.is_empty());
    }

    #[test]
    fn a_page_fault_is_said() {
        let events = [ev(2, EventKind::DeviceLostDred, [0, 0xdb54_04000, 0, 1])];
        let v = &device_lost(&view(&events))[0];
        assert!(v.title.contains("page fault at 0xdb5404000"), "{}", v.title);
    }

    /// A loss with host compaction on says so, with the levels over their
    /// range (2026-12-18).
    #[test]
    fn host_compaction_and_levels_over_their_range_are_told() {
        let mut tally = ev(1, EventKind::RtCompaction, [40, 3, crate::payload::pack_u32x2(5, 1), 0]);
        tally.aux = 1;
        let events = [tally, ev(2, EventKind::DeviceLostDred, [0x3592_426e_3e91_42d8, 0xde28_ac000, 187, 1])];
        let v = &device_lost(&view(&events))[0];
        assert!(v.cause.contains("host compaction was on") && v.cause.contains("40 levels"), "{}", v.cause);
        assert!(v.cause.contains("6 ray-tracing bottom levels were built larger"), "{}", v.cause);
        assert!(v.next.iter().any(|n| n.contains("MUD_RT_HOST_COMPACT=0")));
        // (Off and nothing over a range: nothing added.)
        let plain = &device_lost(&view(&events[1..]))[0];
        assert!(!plain.cause.contains("compaction"), "{}", plain.cause);
        // (Visible to the title: the hiding switch is the next step.)
        assert!(v.cause.contains("VISIBLE to the title"), "{}", v.cause);
        assert!(v.next.iter().any(|n| n.contains("MUD_RT_COMPACT_HIDDEN=1")));
    }

    /// With the bit hidden (aux bit 2) the hidden posts and copies are told
    /// from the high halves, the fit counts from the low (2026-12-18).
    #[test]
    fn hidden_posts_and_copies_are_told() {
        let pack = crate::payload::pack_u32x2;
        let mut tally = ev(1, EventKind::RtCompaction, [pack(40, 7), pack(3, 2), 0, 0]);
        tally.aux = 1 | 4;
        let events = [tally, ev(2, EventKind::DeviceLostDred, [0x3592_426e_3e91_42d8, 0xde28_ac000, 187, 1])];
        let v = &device_lost(&view(&events))[0];
        assert!(v.cause.contains("40 levels") && v.cause.contains("3 built as asked"), "{}", v.cause);
        assert!(v.cause.contains("7 compacted-size posts") && v.cause.contains("2 compacting copies"), "{}", v.cause);
        assert!(!v.next.iter().any(|n| n.contains("MUD_RT_COMPACT_HIDDEN=1")));
    }
}
